<div align="center">

<img src="resources/logo.svg" width="100" height="100" alt="Alcor 标志">

# Alcor

![Version](https://img.shields.io/badge/版本-v1.2.0-009498)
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

Alcor 提供**标准模式**、**极简网格**和**极简单行横条**三种桌面浮窗样式，可在编辑器内随时切换，也可绑定快捷键一键轮转；支持「按一次切换显隐」与「按住显示，松手隐藏」两种触发方式。浮窗默认置顶并开启鼠标穿透，三种样式的位置、布局、磨砂底板与纯透明效果各自独立保存。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-standard.gif" width="100%" alt="Alcor 桌面悬浮监控标准模式拖动与透明切换"><br>
<b>标准模式</b><br>
<sub>左列紧凑读数配右列实时曲线，信息完整清晰</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor 桌面悬浮监控极简网格拖动与透明切换"><br>
<b>极简网格</b><br>
<sub>隐藏文字标签，仅保留彩色图标与紧凑读数</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor 桌面悬浮监控极简单行横条拖动与透明切换"><br>
<b>极简单行横条</b><br>
<sub>横向紧凑排布，贴边显示少占视野</sub>
</td>
</tr>
</table>

- **游戏功能三态总开关（默认关闭）**：可在「设置 → 常规与外观 → 游戏功能」选择**关闭 / 仅此处显示 / 全部显示**。关闭时停用帧率采集与 RTSS 轮询并隐藏各处游戏入口，日常办公零干扰；开启后提供免注入帧率采集、可选 RTSS 扩展指标、多显卡独立分组与按游戏自动切换预设。
- **多显卡与多预设管理**：多显卡按任务管理器顺序独立选择，支持保存多套布局预设，也可在检测到游戏启动时自动切换预设。

---

<a id="自由拼装画布"></a>
## 自由拼装画布：所见即所得排布桌面监控

三种桌面监控样式均集成在独立编辑窗口中，画布直接显示本机实时硬件读数，编辑时真实桌面浮窗同步变化。网格模式下拖动卡片自动吸附避让、右下角自由缩放尺寸与列数；单行横条模式采用「顶部实时横条预览 + 下方垂直分组列表」，分组与指标均可拖拽排序，并内置分隔符开关与独立的「时间」分组。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-standard.gif" width="100%" alt="Alcor 标准模式自由拼装画布拖拽与缩放"><br>
<b>标准模式拼装</b><br>
<sub>拖拽自动避让，自由调整卡片尺寸</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-grid.gif" width="100%" alt="Alcor 极简网格拼装画布与列数调节"><br>
<b>极简网格拼装</b><br>
<sub>紧凑格子自由排布，随时调整列数</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-strip.gif" width="100%" alt="Alcor 单行横条实时预览与垂直整行拖拽"><br>
<b>单行横条编辑</b><br>
<sub>顶部实时预览，下方垂直整行拖拽避让</sub>
</td>
</tr>
</table>

---

<a id="任务栏硬件监控"></a>
<a id="任务栏音乐播放器"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/taskbar-monitor.gif" width="100%" alt="Alcor 任务栏硬件监控实时编辑、底板透明度与悬停详情卡片">
</td>
<td width="48%" valign="middle">
<h3>任务栏硬件监控增强</h3>
<p>在原有任务栏监控基础上，强化了笔记本电池状态显示、透明与副屏停靠以及独立可视化编辑体验。</p>
<ul>
<li><b>电池功率与健康悬停</b>：笔记本任务栏实时显示电量与充放电功率，悬停即可查看剩余续航与电池健康度；非曲线类指标自动紧凑双行排布。</li>
<li><b>底板纯透明与副屏停靠</b>：支持将底板透明度无级调至纯透明，可停靠主屏或副屏任务栏，并可在任务栏上直接拖动调整偏移。</li>
<li><b>与播放器避让及多显卡区分</b>：与任务栏音乐播放器同屏时自动分居两侧避免重叠；独立编辑窗口内按 <code>GPU 0 / GPU 1</code> 清晰区分多显卡并支持拖拽排序。</li>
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
<li><b>进度控制、副屏停靠与偏移调节</b>：支持卡片内拖动进度条，可停靠主屏或副屏任务栏，并支持左右独立偏移微调。</li>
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
<img src="docs/images/recording-replay.gif" width="100%" alt="Alcor 硬件录屏音频设置、3 秒居中透明倒数与防录屏角落计时浮标">
</td>
<td width="48%" valign="middle">
<h3>硬件录屏、即时回放与音频系统</h3>
<p>手动录屏与后台即时回放共用同一套显卡硬件编码管线，显著降低 CPU 占用；录屏中途可随时暂停与继续，回放时长支持 <code>15–600 秒</code> 自由设置并在后台导出 MP4。</p>
<ul>
<li><b>低失真音频与蓝牙防切通话</b>：麦克风捕获优先媒体角色，避免蓝牙耳机开录被强制切入低音质通话通道；采用软限幅混音与低延迟漂移校正，消除爆音与长时间录制音画偏移。</li>
<li><b>完整音频设置与双音轨 MP4</b>：展开「音频设置」可选系统输出设备与麦克风，录制中实时调节系统声音量与麦增益（不改 Windows 外放音量），内置本地轻算力<b>降噪门限</b>、<b>人声自动闪避</b>及<b>双音轨独立保存</b>。</li>
<li><b>录制静音快捷键与防录屏浮标</b>：支持绑定全局快捷键仅静音录制流中的麦克风（不改系统静音状态），并在防录屏角落计时标中同步显示静音图标；开录前提供 3 秒居中无底框透明倒数。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>HDR 快捷截图</h3>
<p>平时不占用抓屏与显卡资源，按下快捷键时即刻抓取当前屏幕并保存为无损 PNG。</p>
<ul>
<li><b>HDR 色彩正常还原</b>：开启 Windows HDR 时自动还原自然色彩，避免画面发灰过曝；有后期需求也可切换保留原生 HDR 图片。</li>
<li><b>便捷归档与分享</b>：支持自动复制到剪贴板、按前台软件名自动分文件夹保存，单击保存通知即可定位文件。</li>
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
<p>需要将参考资料固定在前台，或把窗口调成半透明放在一旁时，在进程列表选中或拖动顶部准星到目标窗口即可操作。</p>
<ul>
<li><b>置顶与透明度调节</b>：支持对常规窗口一键置顶与平滑调节透明度，随时可一键还原（受系统权限保护的窗口除外）。</li>
<li><b>临时详情抽屉</b>：平时关闭详情面板时，使用准星抓窗仅临时展开操作，关闭后仍维持原有折叠偏好；顶部性能概览也可按需隐藏。</li>
<li><b>自动防遮挡与退出还原</b>：置顶外部窗口不会把 Alcor 自身挡在底层，软件退出时会自动还原修改过的窗口，也可在托盘中一键全部恢复。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>单应用管控与混合架构核心绑定</h3>
<p>支持直接对单个程序静音或通过防火墙禁止联网，并可按大小核规则自动管理常用程序。</p>
<ul>
<li><b>混合架构大小核分配</b>：在支持大小核区分的处理器上，可按性能核、能效核、低功耗核或自定义逻辑核心设置自动规则，启动时自动应用。</li>
<li><b>单应用静音与防火墙禁网</b>：在进程右键菜单即可一键静音单个程序，或通过 Windows 防火墙同步阻止出站与入站连接（底层自动保护系统核心进程与 Alcor 自身，防火墙关闭时主动提示）。</li>
<li><b>状态标识与连接筛选</b>：进程名称旁直观显示音频与联网状态图标（7 项可独立开关），「连接」页支持一键筛选<b>仅看监听端口</b>、标注对外开放状态，并在更多菜单提供<b>已禁网程序</b>集中恢复入口。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/process-rules.gif" width="100%" alt="Alcor 单应用管控、混合架构核心绑定与连接页监听筛选">
</td>
</tr>
</table>

<a id="故障与卡顿追踪"></a>
<a id="ai-助手访问"></a>
<table>
<tr>
<td width="52%" align="center" valign="middle">
<img src="docs/images/diagnostics.gif" width="100%" alt="Alcor 故障追踪、系统卡顿追踪、睡眠记录与脱敏 ZIP 诊断包导出">
</td>
<td width="48%" valign="middle">
<h3>系统诊断：卡顿追踪、故障留存、睡眠记录与电池健康</h3>
<p>在「系统」页统一提供故障追踪、卡顿追踪与睡眠记录三大诊断工具，并在电池页提供长期健康度走势，均按需启用、关闭时零后台开销。</p>
<ul>
<li><b>全系统卡顿追踪（含波形图）</b>：自动捕获前台窗口无响应（≥ 2 秒）、显卡驱动重置（<code>TDR 4101</code>）、USB/蓝牙异常重置及深度驱动排查 <code>.sys</code> 高延迟尖峰，支持全局手动标记与展开查看卡顿波形图；开启游戏功能后同步联动游戏逐帧掉帧追踪。</li>
<li><b>故障追踪与资源泄漏监测</b>：后台循环记录温度、功耗与负载，异常重启后自动锁定现场并对比驱动/BIOS 变更；持续监测进程内存、显存与内核内存异常增长，支持导出脱敏 ZIP 诊断包（附 AI 分析提示词）。</li>
<li><b>睡眠记录与电池健康走势</b>：按需解析 Windows 睡眠/现代待机与唤醒源及每小时耗电率；笔记本在「性能 → 电池 → 详情」提供长期电池健康度折线图，并在外接电源功率不足时温和提示。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI 助手访问（MCP）分级写入授权</h3>
<p>在「设置 → 权限与系统」开启本地 MCP 接入后，除只读查询外，Alcor 额外提供两级独立写入授权与核心进程保护。</p>
<ul>
<li><b>两级按需授权</b>：默认仅只读，「允许调整组件与录屏控制」和「允许调整进程调度与游戏名单」需单独勾选，不开放强杀进程或停用服务等高危操作。</li>
<li><b>核心进程底层保护</b>：即使开启配置权限，Windows 核心系统进程与 Alcor 自身也会在后端强制保护，防止误操作影响系统稳定。</li>
</ul>
</td>
<td width="52%" align="center" valign="middle">
<img src="docs/images/mcp.gif" width="100%" alt="Alcor 游戏功能总开关与 MCP 两级独立写入授权">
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
<h3>统一系统通知、锁定键提示与独立硬件预警</h3>
<p>锁定键切换、录屏回放、快捷截图、硬件预警与离电高耗电提醒统一采用轻量 Windows 11 磨砂浮窗，清晰醒目且不抢占当前窗口焦点。</p>
<ul>
<li><b>锁定键状态一目了然</b>：按下 <b>Caps Lock、Num Lock、Scroll Lock、Insert</b> 时即时显示开关状态，适合外接无指示灯键盘使用。</li>
<li><b>多通知自动顺排</b>：多条通知同时触发时自动纵向排列，同类状态在原位更新，避免相互遮挡。</li>
<li><b>全屏静默与独立硬件预警</b>：各模块均可单独设置弹出位置、停留时间与「全屏时隐藏」；「组件 → 阈值」额外提供独立的 CPU/GPU 超温与高内存预警。</li>
</ul>
</td>
</tr>
</table>

---

## 更多实用细节

<table>
<tr>
<td width="50%" valign="top"><b>笔记本电源与续航适配</b><br>插电与电池模式自动切换采样与动画节奏，支持按游戏自动切换电源计划（兼容 Windows 11 三档电源模式），离电可自动暂停即时回放、休眠帧率监控并提醒高耗电后台进程。</td>
<td width="50%" valign="top"><b>Wi-Fi 链路与内存颗粒识别</b><br>「性能 → 网络」连接 Wi-Fi 时自动展示信号强度、频段/信道、制式与收发协商速率；内存详情在可读设备上展示颗粒厂商与 XMP/EXPO 规格。</td>
</tr>
<tr>
<td width="50%" valign="top"><b>本地缓存按需清理</b><br>在「设置 → 常规与外观」展开即可扫描 <code>data/</code> 目录下回放缓存、故障日志和卡顿记录的占用情况，支持按类清理，同时保护配置文件。</td>
<td width="50%" valign="top"><b>配置一键导出与导入</b><br>将设置、阈值、进程规则、游戏名单、监控预设与界面偏好打包为单个文件，换机或重装系统后可快速恢复常用配置。</td>
</tr>
</table>

---

## 系统要求、权限说明与默认快捷键

### 系统要求与权限边界

| 项目 | 说明 |
|---|---|
| **运行环境** | Windows 10 / Windows 11（64 位 `x86_64`），绿色便携免安装，解压即可运行 |
| **硬件录屏与回放** | 需系统具备硬件编码能力与对应显卡驱动（支持 NVIDIA NVENC、AMD AMF、Intel QSV；不含无编码单元的入门显卡） |
| **普通权限可用** | 桌面与任务栏监控、免注入帧率采集、录屏/回放与音频混音、HDR 截图、任务栏音乐控制与单应用调音、常规进程与窗口控制、常规故障/卡顿追踪、睡眠记录与电池健康、只读/分级 MCP |
| **可选组件 / 管理员权限** | 部分 CPU 温度与封装功耗需启用特权服务并安装 **PawnIO**；扩展帧时间/低帧率指标可按需搭配 **RTSS**；单应用防火墙禁网、控制管理员窗口、替换系统任务管理器及深度驱动排查需管理员权限 |

### 默认快捷键（均可在界面内修改或清空）

| 功能 | 默认快捷键 | 说明 |
|---|---|---|
| 显示 / 隐藏桌面监控 | <kbd>Ctrl</kbd> + <kbd>I</kbd> | 支持「按一次切换显隐」或「按住显示，松手隐藏」两种触发方式 |
| 轮转切换桌面监控样式 | `未绑定` | 可在桌面监控编辑器「窗口与热键」中按需绑定，在三种样式间循环切换 |
| 开始 / 停止屏幕录制 | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | 默认开启 3 秒居中透明倒数，倒数中再按可取消 |
| 暂停 / 继续屏幕录制 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | 仅在手动录屏进行中生效 |
| 录制麦克风静音 | `未绑定` | 仅静音录制/回放中的麦克风输入，不影响 Windows 系统麦克风状态 |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | 可配合按游戏自动启停与离电策略 |
| 保存即时回放片段 | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | 在后台打包为 MP4 文件 |
| 快捷截图 | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | 保存无损 PNG，支持自动 HDR 色彩还原或保留原生 HDR |
| 手动标记卡顿 / 标记进入游戏 | `未绑定` | 可在「系统 → 卡顿追踪」中按需绑定（「标记进入游戏」在开启游戏功能后显示） |

---

## 下载、使用与卸载

1. 从 [Releases](https://github.com/LunarRapids/Alcor/releases/latest) 下载 `Alcor-x64.zip`，解压至任意可写目录后运行 `alcor.exe` 即可（支持应用内自动更新）。
2. 所有配置文件、监控预设、缓存、电池健康记录与追踪日志均保存在程序同级的 `data/` 目录内。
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
<sub>极简模式单行横条拼装画布</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-replay.png" width="420" alt="Alcor 深色主题 录制与回放音频设置"><br>
<sub>录制与回放音频设置（降噪门限、人声闪避与双音轨）</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-stutter.png" width="420" alt="Alcor 深色主题 系统卡顿追踪"><br>
<sub>系统诊断与卡顿追踪</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-mcp.png" width="420" alt="Alcor 深色主题 AI 助手访问 MCP 两级授权"><br>
<sub>AI 助手访问两级独立写入授权</sub>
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
