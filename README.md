<div align="center">

<img src="resources/logo.svg" width="100" height="100" alt="Alcor 标志">

# Alcor

![Version](https://img.shields.io/badge/版本-v1.1.3-009498)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/原生构建-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/开源协议-AGPL--3.0-A42E2B)

**简体中文** | [English](readme/README.en.md) | [更新日志](changelog/zh-CN.md) | [下载最新版](https://github.com/LunarRapids/Alcor/releases/latest)

</div>

<br>

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 拓展而来，把常用的 Windows 桌面与系统工具整合在同一个轻量原生应用里：自由拼装桌面与任务栏硬件监控，在任务栏直接控制音乐播放与单应用音频，按需进行硬件录屏、即时回放与 HDR 截图；支持锁定键提示、常用窗口置顶与透明度调节、进程规则与核心绑定；遇到异常重启或游戏卡顿时可留存现场数据辅助排查，也支持按需接入本地 AI 助手协同查看与配置。

---

<a id="桌面悬浮监控"></a>
## 桌面悬浮监控：三种样式，磨砂或透明随时切换

Alcor 提供**标准网格**、**极简网格**和**极简单行横条**三种悬浮样式，默认置顶并开启鼠标穿透，日常办公和游戏时不易误触。需要调整位置时，在顶部解锁即可拖动；三种样式的位置、布局与透明度各自独立保存，可在磨砂底板和纯透明效果之间随时切换。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-standard.gif" width="100%" alt="Alcor 桌面悬浮监控标准网格拖动与透明切换"><br>
<b>标准网格</b><br>
<sub>带标签与实时曲线，信息完整清晰</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor 桌面悬浮监控极简网格拖动与透明切换"><br>
<b>极简网格</b><br>
<sub>隐藏文字标签，仅保留图标与读数</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor 桌面悬浮监控极简单行横条拖动与透明切换"><br>
<b>极简单行横条</b><br>
<sub>横向紧凑排布，贴边显示少占视野</sub>
</td>
</tr>
</table>

- **免注入帧率监控**：内置基于 Windows 系统自带机制的帧率采集，不向游戏进程注入 DLL；若需要更详细的帧时间、低帧率波动或图形接口信息，也可按需接入 RTSS。
- **多显卡与多预设管理**：多显卡按任务管理器顺序独立选择，支持保存多套布局预设，也可在检测到游戏启动时自动切换预设。

---

<a id="自由拼装画布"></a>
## 自由拼装画布：所见即所得排布监控内容

三种桌面监控样式都配有可视化编辑画布。网格模式下拖动卡片会自动吸附避让，拖动右下角即可调整尺寸和列数；单行横条模式提供顶部实时预览，点击任意硬件分组即可在右侧勾选指标并调整顺序。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-standard.gif" width="100%" alt="Alcor 标准网格自由拼装画布拖拽与缩放"><br>
<b>标准网格拼装</b><br>
<sub>拖拽自动避让，自由调整卡片尺寸</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-grid.gif" width="100%" alt="Alcor 极简网格拼装画布与列数调节"><br>
<b>极简网格拼装</b><br>
<sub>紧凑格子自由排布，随时调整列数</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-strip.gif" width="100%" alt="Alcor 单行横条实时预览点击编辑"><br>
<b>单行横条编辑</b><br>
<sub>点击顶部预览分组，右侧勾选与排序</sub>
</td>
</tr>
</table>

---

<a id="任务栏硬件监控"></a>
<a id="任务栏音乐播放器"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/taskbar-monitor.gif" width="100%" alt="Alcor 任务栏硬件监控四种风格、无级底板透明度与悬停详情卡片">
</td>
<td width="48%" valign="middle">
<h3>任务栏硬件监控</h3>
<p>直接嵌入 Windows 任务栏，提供<b>标签、曲线、胶囊、大数字</b>四种样式；运行时间、剩余续航等不含曲线的指标会自动排成紧凑双行，节省横向空间。</p>
<ul>
<li><b>底板透明可调</b>：支持调节底板透明度直至纯透明，同时保持文字与数字清晰易读。</li>
<li><b>悬停查看详情</b>：鼠标悬停弹出详情卡片，笔记本可同时查看实时充放电功率、剩余续航与电池健康度。</li>
<li><b>支持副屏与阈值提醒</b>：可停靠至主屏或副屏任务栏，温度或占用超过阈值时自动变色提示。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>任务栏音乐播放器</h3>
<p>嵌入任务栏显示当前播放内容，与任务栏监控同屏时<b>一左一右自动避让互换</b>，避免重叠；无播放内容时可自动隐藏。</p>
<ul>
<li><b>独立调节媒体音量</b>：悬停展开卡片后，可直接调整当前播放软件自身的音量，不影响系统总音量。</li>
<li><b>单应用输出设备切换</b>：可将当前音乐软件临时切换到耳机或音箱等其他输出设备，软件退出后自动恢复系统默认。</li>
<li><b>长标题优雅省略</b>：标题过长时优先省略歌名，保持来源软件名清晰可见；支持拖动进度条与副屏任务栏停靠。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/taskbar-media.gif" width="100%" alt="Alcor 任务栏音乐播放器智能换位、应用媒体音量与单应用输出设备切换">
</td>
</tr>
</table>

<a id="硬件录屏与即时回放"></a>
<a id="hdr-快捷截图"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/recording-replay.gif" width="100%" alt="Alcor 硬件录屏 3 秒居中透明倒数、防录屏角落计时浮标与即时回放保存">
</td>
<td width="48%" valign="middle">
<h3>硬件录屏与即时回放</h3>
<p>手动录屏与后台即时回放共用同一套显卡硬件编码管线，显著降低 CPU 占用；录屏中途可随时暂停与继续，不会中断后台回放。</p>
<ul>
<li><b>3 秒居中透明倒数</b>：开录前在屏幕中央显示无底框倒数，随系统深浅色自动切换字色，不会被录进画面；倒数期间再按快捷键即可取消。</li>
<li><b>防录屏角落计时标</b>：屏幕角落仅向用户显示录制时长与暂停状态，不进入最终视频画面。</li>
<li><b>后台导出 MP4</b>：常用帧率与码率自由设置，也可一键应用推荐码率；保存回放时在后台打包文件，尽量减少对前台操作的干扰。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>HDR 快捷截图</h3>
<p>平时不占用抓屏与显卡资源，按下快捷键时即刻抓取当前屏幕并保存为无损 PNG。</p>
<ul>
<li><b>HDR 色彩正常还原</b>：开启 Windows HDR 时自动还原自然色彩，避免画面发灰过曝；有后期需求也可切换保留 HDR 原图。</li>
<li><b>便捷归档与分享</b>：支持自动复制到剪贴板、按前台软件名自动分文件夹保存，点击保存通知即可定位文件。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/hdr-screenshot.gif" width="100%" alt="Alcor Ctrl+F11 HDR 快捷截图自动色调映射对比与保存通知">
</td>
</tr>
</table>

<a id="窗口置顶与透明度控制"></a>
<a id="进程规则与核心绑定"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/window-control.gif" width="100%" alt="Alcor 准星抓窗、临时详情抽屉、窗口一键置顶与无级透明度调节">
</td>
<td width="48%" valign="middle">
<h3>窗口置顶与透明度控制</h3>
<p>需要把参考资料固定在前台，或把攻略窗口调成半透明放在一旁时，在进程列表选中或拖动顶部准星到目标窗口即可操作。</p>
<ul>
<li><b>置顶与透明度调节</b>：支持对大多数常规窗口一键置顶与平滑调节透明度，随时可一键还原（受系统权限保护的窗口除外）。</li>
<li><b>临时详情抽屉</b>：平时关闭详情面板时，使用准星抓窗仅临时展开操作，关闭后仍维持原有折叠偏好；顶部性能概览也可按需隐藏。</li>
<li><b>自动防遮挡与退出还原</b>：置顶外部窗口不会把 Alcor 自身挡在底层，软件退出时会自动还原修改过的窗口，也可在托盘中一键全部恢复。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>进程规则与核心绑定</h3>
<p>为常用游戏或后台软件配置一次规则后，程序启动时会自动应用设定的优先级、效率模式与 CPU 核心绑定。</p>
<ul>
<li><b>混合架构大小核分配</b>：在支持大小核区分的处理器（如 Intel 混合架构及部分 AMD 异构处理器）上，可按性能核、能效核、低功耗核直接分配规则。</li>
<li><b>自定义指定核心</b>：所有处理器均支持展开核心列表手动勾选指定逻辑核心（如为多 CCD / X3D 处理器手动指定范围），并可立即应用到已运行的进程。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/process-rules.gif" width="100%" alt="Alcor 进程自动化规则、效率模式与性能核能效核混合架构绑定">
</td>
</tr>
</table>

<a id="故障与卡顿追踪"></a>
<a id="ai-助手访问"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/diagnostics.gif" width="100%" alt="Alcor 故障追踪、游戏卡顿追踪、深度驱动排查与脱敏 ZIP 诊断包导出">
</td>
<td width="48%" valign="middle">
<h3>故障追踪、游戏卡顿追踪与资源泄漏监测</h3>
<p>遇到意外黑屏重启或游戏偶发卡顿时，可在「系统」页开启后台记录，留存现场数据并导出诊断包，帮助缩小排查范围。</p>
<ul>
<li><b>异常重启现场留存</b>：后台循环记录温度、功耗与负载，异常重启后自动锁定重启前的数据，并对比近期驱动、系统与 BIOS 变动，一并收集相关系统报错日志。</li>
<li><b>游戏掉帧与驱动排查</b>：在内存中持续记录游戏帧时间，遇到明显掉帧时自动保存前后快照；排查疑难卡顿时可临时开启管理员<b>深度驱动排查</b>，统计高延迟的底层 <code>.sys</code> 驱动作为参考。</li>
<li><b>资源泄漏监测与脱敏导出</b>：持续监测进程内存、显存与系统内核内存的异常增长；导出的 ZIP 诊断包会自动隐藏路径等敏感信息，并附带可直接使用的 AI 分析提示词。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI 助手访问（MCP）</h3>
<p>在「设置 → 权限与系统」中开启本地 MCP 接入后，本机 AI 助手可直接读取实时硬件状态、进程信息与卡顿日志，辅助分析问题或调整监控布局。</p>
<ul>
<li><b>分级按需授权</b>：开启后默认仅允许只读查询，「允许调整组件与媒体控制」和「允许调整进程规则与游戏名单」需单独勾选，不开放强杀进程或停用服务等高危操作。</li>
<li><b>核心进程底层保护</b>：即使开启配置权限，Windows 核心系统进程与 Alcor 自身也会在后端强制保护，防止误操作影响系统稳定。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/mcp.gif" width="100%" alt="Alcor MCP 两级授权开关与本机 AI 助手实时调用及系统进程硬编码保护">
</td>
</tr>
</table>

<a id="系统通知与锁定键提示"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/notifications.gif" width="100%" alt="Alcor 锁定键即时提示与多条系统通知纵向顺排不重叠及位置时长调节">
</td>
<td width="48%" valign="middle">
<h3>统一系统通知与锁定键提示</h3>
<p>锁定键切换、录屏回放、快捷截图与离电高耗电提醒统一采用轻量 Windows 11 磨砂浮窗，清晰醒目且不抢占当前窗口焦点。</p>
<ul>
<li><b>锁定键状态一目了然</b>：按下 <b>Caps Lock、Num Lock、Scroll Lock、Insert</b> 时即时显示开关状态，适合外接无指示灯键盘使用。</li>
<li><b>多通知自动顺排</b>：多条通知同时触发时自动纵向排列，同类状态在原位更新，避免相互遮挡。</li>
<li><b>位置与时长可自定义</b>：各模块均可单独设置弹出位置与停留时间，全屏游戏时自动切换为免打扰穿透显示。</li>
</ul>
</td>
</tr>
</table>

---

## 更多实用细节

<table>
<tr>
<td width="33.3%" valign="top"><b>笔记本电源与续航适配</b><br>插电与电池模式自动采用不同的采样和动画节奏，离电时可自动暂停即时回放或休眠帧率监控；无电池的台式机自动隐藏相关选项。</td>
<td width="33.3%" valign="top"><b>本地缓存按需清理</b><br>在「设置 → 常规与外观」展开即可扫描 <code>data/</code> 目录下回放缓存、故障日志和卡顿记录的占用情况，支持按类清理，同时保护配置文件。</td>
<td width="33.3%" valign="top"><b>配置一键导出与导入</b><br>将设置、阈值、进程规则、游戏名单、监控预设与界面偏好打包为单个文件，换机或重装系统后可快速恢复常用配置。</td>
</tr>
</table>

---

## 系统要求、权限说明与默认快捷键

### 系统要求与权限边界

| 项目 | 说明 |
|---|---|
| **运行环境** | Windows 10 / Windows 11（64 位 `x86_64`），绿色便携免安装，解压即可运行 |
| **硬件录屏与回放** | 需系统具备硬件编码能力与对应显卡驱动（支持 NVIDIA NVENC、AMD AMF、Intel QSV；不含无编码单元的入门显卡） |
| **普通权限可用** | 桌面与任务栏监控、免注入帧率采集、录屏与回放、HDR 截图、任务栏音乐控制与单应用调音、常规进程与窗口控制、常规故障与卡顿追踪、只读/分级 MCP |
| **可选组件 / 管理员权限** | 部分 CPU 温度与封装功耗需启用特权服务并安装 **PawnIO**；扩展帧时间/低帧率指标可按需搭配 **RTSS**；控制管理员窗口、替换系统任务管理器及深度驱动排查需管理员权限 |

### 默认快捷键（均可在界面内修改或清空）

| 功能 | 默认快捷键 | 说明 |
|---|---|---|
| 显示 / 隐藏桌面监控 | <kbd>Ctrl</kbd> + <kbd>I</kbd> | 全局切换桌面悬浮监控可见性 |
| 开始 / 停止屏幕录制 | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | 默认开启 3 秒居中透明倒数，倒数中再按可取消 |
| 暂停 / 继续屏幕录制 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | 仅在手动录屏进行中生效 |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | 可配合按游戏自动启停与离电策略 |
| 保存即时回放片段 | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | 在后台打包为 MP4 文件 |
| 快捷截图 | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | 保存无损 PNG，支持自动 HDR 色彩还原或保留原图 |
| 手动标记卡顿 / 标记进入游戏 | `未绑定` | 可在「系统 → 游戏卡顿追踪」中按需绑定 |

---

## 下载、使用与卸载

1. 从 [Releases](https://github.com/LunarRapids/Alcor/releases/latest) 下载 `Alcor-x64.zip`，解压至任意可写目录后运行 `alcor.exe` 即可（支持应用内自动更新）。
2. 所有配置文件、监控预设、缓存与追踪记录均保存在程序同级的 `data/` 目录内。
3. 如需卸载，请运行程序目录内的 `uninstall-alcor.bat`，脚本会自动停止进程并清理自启项、特权服务与任务管理器替换。**脚本默认保留同级 `data/` 目录以及录制的视频和截图**，如需彻底清除配置，手动删除 `data/` 即可。

---

## 参考速查

<details>
<summary>深色主题界面预览（2×2 高清静态图）</summary>
<br>
<table>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-minimal.png" width="420" alt="Alcor 深色主题 极简单行横条拼装面板"><br>
<sub>极简模式单行横条拼装面板</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-replay.png" width="420" alt="Alcor 深色主题 录制与回放"><br>
<sub>录制与回放（含 3 秒倒数与连续码率调节）</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-stutter.png" width="420" alt="Alcor 深色主题 游戏卡顿追踪"><br>
<sub>系统页统一侧栏与游戏卡顿追踪</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-mcp.png" width="420" alt="Alcor 深色主题 AI 助手访问 MCP 两级授权"><br>
<sub>权限与系统 AI 助手访问两级独立授权</sub>
</td>
</tr>
</table>
</details>

<details>
<summary>高级与开发者技术说明（本地接口 / 从源码构建）</summary>
<br>

- **本地遥测共享内存**：可在「设置 → 权限与系统」按需开启只读共享内存接口（`Local\AlcorTelemetryV1`），向本机其他程序开放实时硬件与帧率数据。
- **本地 MCP 启动命令**：在界面启用后，客户端通过 `alcor.exe --mcp` 以标准输入输出（stdio）方式连接。
- **从源码构建**：需要 Windows 10 / 11 x64、Rust 1.85+（`stable-x86_64-pc-windows-msvc` 工具链）与 Node.js。

```powershell
git clone https://github.com/LunarRapids/Alcor.git
cd Alcor
node scripts/build.mjs
```

生成的发布版可执行程序位于 `target\release\alcor.exe`。

</details>

---

## 开源致谢与许可证

- 本项目基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 拓展而来。
- 任务栏媒体悬浮卡片的设计参考了开源项目 [FluentFlyout](https://github.com/unchihugo/FluentFlyout)。
- 遵循 **GNU Affero General Public License v3.0 or later（AGPL-3.0-or-later）** 协议开源，完整许可证见 [LICENSE](LICENSE)，第三方依赖声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
