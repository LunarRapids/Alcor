<div align="center">

<img src="resources/logo.svg" width="112" height="112" alt="Alcor 标志">

# Alcor

**基于 Argus 重构的轻量、高性能 Windows 系统管理、悬浮监控与即时回放工具**

![Version](https://img.shields.io/badge/版本-v1.0.0-2f80ed)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/语言-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/许可证-AGPL--3.0--or--later-A42E2B)

**简体中文** · [English](readme/README.en.md)

</div>

<br>

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 重构，融合 [FluentFlyout](https://github.com/unchihugo/FluentFlyout) 部分组件交互与 Xbox Game Bar 风格性能浮窗，全部采用 **Rust + Windows NT 原生接口、GPUI / DirectComposition 原生渲染、按需 PawnIO 内核传感器与 NVIDIA、AMD、Intel 硬件编码（NVENC / AMF / QSV）** 构建。

<p align="center">
  <img src="docs/images/processes.png" width="840" alt="Alcor 主界面 — 进程与原生资源监视">
</p>

## ✨ 核心功能

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/images/desktop-hud.png" width="390" alt="Alcor 桌面悬浮监控">
<br><br>
<b>桌面悬浮监控（Xbox Game Bar 风格）</b><br>
独立重构的性能浮窗：左侧按 CPU / GPU 0 / GPU 1 / 内存 / 磁盘（读写拆分）/ 网络（收发拆分）/ 系统 / 帧率清晰分类，支持全分组（含帧率）拖拽排序、右侧 60 秒实时曲线切换与隐藏、100% 纯透明或深浅色毛玻璃、鼠标穿透、边缘自由缩放与超阈值变色。
</td>
<td width="50%" valign="top">
<img src="docs/images/performance.png" width="390" alt="全硬件性能与帧率监测">
<br><br>
<b>全硬件监测底座与零注入游戏帧率（继承自 <a href="https://github.com/Ray-lea/Argus">Argus</a>）</b><br>
保留原生进程管理（应用/树状/列表视图、文件占用、进程规则）、分核 CPU / GPU / 磁盘 / 网络 / 电池性能视图与任务栏左侧监控；同时通过特权服务按需启停 Windows <code>DXGI / DxgKrnl Present</code> ETW 会话，无需向游戏注入 DLL 即可采集 <b>FPS</b> 与 <b>1% Low 最低帧</b>。
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/images/components-desktop.png" width="390" alt="高度模块化组件定制">
<br><br>
<b>模块化组件配置与即时回放</b><br>
多显卡（核显 + 独显）、多磁盘与多网卡分项勾选，支持单独开启/隐藏任意读数并实时联动桌面与任务栏组件；内置三厂商硬件即时回放（NVENC / AMF / QSV），支持 720p–原生分辨率、30/60/120 FPS、推荐与自定义码率、HDR 色调映射或 10-bit PQ 及 10–1800 秒回放缓冲。
</td>
<td width="50%" valign="top">
<img src="docs/images/components-media.png" width="390" alt="任务栏媒体组件与锁定键浮窗">
<br><br>
<b>任务栏媒体组件与锁定键浮窗（参考 <a href="https://github.com/unchihugo/FluentFlyout">FluentFlyout</a>）</b><br>
基于原生 Win32 DirectComposition 复刻并重构任务栏媒体控制器（切换曲目自动滚动一次、暂停封面暗化、可拖拽进度条与上方亚克力控制飞出面板），支持按需禁用悬停或左键切换弹窗；同时提供 Win11 亚克力锁定键提示与最高置顶回放状态浮窗。
</td>
</tr>
</table>

<table>
<tr>
<td width="50%" valign="top"><b>极致低功耗与休眠调度</b><br>后台工作线程启用 EcoQoS；主窗口隐藏或最小化时跳过进程表与重绘快路径并释放闲置内存；熄屏或完全空闲自动退避休眠；笔记本合盖自动暂停并释放即时回放显卡采集。</td>
<td width="50%" valign="top"><b>高刷屏限帧低开销录制</b><br>高刷新率显示器录制 30/60 FPS 时采用高精度等待定时器限频休眠，配合 8 帧纹理循环池与按需休眠 WASAPI 音频回调，大幅降低 DXGI 与 GPU 空转功耗。</td>
</tr>
<tr>
<td width="50%" valign="top"><b>硬件信息与系统日志目录</b><br>在「关于」页按需静态读取主板、BIOS、处理器、内存、显卡、显示器、存储、NPU、声卡与网卡原始规格并支持一键复制（无后台轮询开销），集成 8 个 Windows 系统日志与崩溃转储目录快捷打开入口。</td>
<td width="50%" valign="top"><b>电源感知与绿色便携部署</b><br>笔记本切换至电池供电时弹出最顶层可交互提示；全局快捷键兼容全屏游戏底层按键捕获；回放导出与切片缓存目录迁移设备后自动映射至当前用户的 <code>Videos</code> 目录，附带纯批处理一键安装与彻底卸载脚本。</td>
</tr>
</table>

## 📦 下载与部署

在仓库 **Releases** 页面下载最新压缩包 `Alcor-Enhanced-x64.zip`，解压后包含以下文件：

| 文件 | 说明 |
| --- | --- |
| `alcor.exe` | Alcor 主程序（x64 绿色单文件） |
| `install-alcor.bat` | 一键安装脚本，部署至 `%LOCALAPPDATA%\Alcor` 并配置目录与启动项 |
| `uninstall-alcor.bat` | 一键彻底卸载脚本，清理进程、服务、计划任务、快捷方式与残留配置 |

> [!TIP]
> 硬件温度/功耗内核采集与游戏帧率监测可在应用「设置 → 权限与系统」中按需开启特权服务。

## 💻 系统要求

- **操作系统**：Windows 10 22H2（19045）及以上 / Windows 11（x64）
- **基础图形接口**：支持 DirectX 11 的显示适配器

### 即时回放硬件支持清单

即时回放仅在具备独立硬件编码器的显卡上准入（自动优先选用 **AV1**，否则按 **HEVC → H.264** 降级，绝不回落至高占用的 CPU 软件编码）：

| 厂商 | 硬件编码架构 | 支持设备与编码优先级 | 已排除设备（无硬件编码模块或驱动过旧） |
| --- | --- | --- | --- |
| **NVIDIA** | `NVENC` MFT | GeForce GTX / RTX 系列桌面及移动 GPU；**RTX 40 / RTX 50** 系列优先 **AV1**，其余支持型号使用 **HEVC / H.264** | `GT 1030`、`GT 710`、`GT 730`、`MX110`–`MX570`（`MX1*`–`MX5*` 及对应无 NVENC 核心代号） |
| **AMD** | `AMF` MFT | Radeon RX 独立显卡与锐龙核显；**RX 7600 / 7700 / 7800 / 7900 / 9070** 及 **Radeon 780M / 880M / 890M** 优先 **AV1**，其余支持型号使用 **HEVC / H.264** | `RX 6400`、`RX 6500`（Navi 24 无硬件编码单元） |
| **Intel** | `QSV` MFT | Skylake（第 6 代酷睿）及之后的 UHD / Iris Xe / Arc 核显与独显；**Intel Arc（Alchemist / Battlemage）与 Core Ultra 核显**优先 **AV1**，其余使用 **HEVC / H.264** | Broadwell（第 5 代）及更早期老旧核显（PCI Device ID 前缀 `0x01`、`0x04`、`0x0A`、`0x0D`、`0x16`、`0x19`） |

## ⌨️ 默认快捷键

| 操作 | 按键 |
| --- | --- |
| 显示 / 隐藏主窗口 | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Esc</kbd>（需在设置启用） |
| 开关桌面悬浮监控 | <kbd>Ctrl</kbd>+<kbd>I</kbd> |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F10</kbd> |
| 保存即时回放片段 | <kbd>Ctrl</kbd>+<kbd>F10</kbd> |
| 搜索进程 / 暂停刷新 | <kbd>Ctrl</kbd>+<kbd>F</kbd> / 按住 <kbd>Ctrl</kbd> |

## 🔧 从源码构建

构建前需准备 `stable-x86_64-pc-windows-msvc`（Rust 1.100.0+）与 Visual Studio Build Tools（C++ 桌面开发与 Windows SDK）。

```powershell
# 开发调试构建
cargo build -p argus --bin alcor

# 发布构建（Fat LTO）
cargo build --release -p argus --bin alcor
cargo build --release -p argus-service --bins
```

## 🙏 致谢

Alcor 构建于以下优秀开源项目之上：

| 项目 | 用途 |
| --- | --- |
| [Argus](https://github.com/Ray-lea/Argus) | Windows NT 原生采集底座、GPUI 界面与特权服务架构 |
| [FluentFlyout](https://github.com/unchihugo/FluentFlyout) | 任务栏媒体组件与锁定键浮窗交互设计参考 |
| [GPUI Kit](https://gpui-kit.com/) | 原生桌面组件、窗口、表格与曲线 |
| [windows-rs](https://github.com/microsoft/windows-rs) | Win32 / WinRT / DXGI / Media Foundation 原生绑定 |
| [PawnIO](https://pawnio.eu/) | 按需内核传感器签名驱动支持 |

全部第三方组件与许可证声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。

## 📄 许可证

本项目基于 Argus 二次开发，依据 [GNU Affero General Public License v3.0 or later](LICENSE)（`AGPL-3.0-or-later`）开源发布。
