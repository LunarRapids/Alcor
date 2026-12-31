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

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 拓展而来，将常用的 Windows 系统管理、硬件监控、媒体控制与诊断工具整合进同一个轻量原生应用：支持桌面与任务栏硬件监控及独立可视化编辑器、任务栏音乐控制与单应用音频切换、带完整音频混音管线的硬件录屏与即时回放、HDR 快捷截图；支持全触屏交互、进程搜索补全与 CPU 核心图、独立进程规则窗口、单应用静音与防火墙禁网、窗口置顶与透明度调节；内置全系统卡顿追踪、故障现场留存、睡眠唤醒记录与电池健康度走势，并支持游戏功能按需开关与本地 AI 助手（MCP）接入。

---

<a id="桌面悬浮监控"></a>
## 桌面悬浮监控与独立编辑器

Alcor 提供**标准模式**、**极简网格**和**极简单行横条**三种桌面浮窗样式，可在编辑器的单行工具栏中切换，也可绑定快捷键一键轮转；支持「按一次切换显隐」与「按住显示，松手隐藏」两种触发方式。浮窗默认置顶并开启鼠标穿透，三种样式的位置、布局、磨砂底板与纯透明效果各自独立保存。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-standard.gif" width="100%" alt="Alcor 桌面悬浮监控标准网格拖动与透明切换"><br>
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

<a id="自由拼装画布"></a>
### 独立桌面监控编辑器：实时读数、分栏编辑与未保存保护

组件页提供实时微缩预览卡片，单击即可打开独立的**编辑桌面监控**窗口（含「布局与拼装」「外观与排版」「窗口与热键」三页），编辑过程中真实桌面浮窗实时跟随变化：

- **所见即所得与真实读数**：网格模式支持拖拽自动避让、右下角缩放尺寸、列数调节与 `50%–150%` 画布缩放；单行横条模式提供「顶部实时横条预览 + 下方垂直分组列表」，分组与指标均支持整行抬起拖拽避让，并直接显示本机实时硬件读数。
- **分栏撤销、统一保存与自动回退**：三页各自拥有独立的撤销/重做历史（`Ctrl+Z` / `Ctrl+Y`），标题栏提供统一的**保存**（`Ctrl+S`）与**另存为…**入口；未保存时关闭窗口会弹出确认提示，选择放弃可自动将浮窗与设置还原至上次保存状态。
- **游戏功能三态总开关（默认关闭）**：可在「设置 → 常规与外观 → 游戏功能」选择**关闭 / 仅此处显示 / 全部显示**。关闭时彻底停用帧率采集与 RTSS 轮询并隐藏各处游戏入口，保持办公场景零干扰、零后台开销；开启后自动恢复默认布局中的帧率卡片（已自定义布局则保持原样），支持免注入 ETW 帧率采集、可选 RTSS 扩展指标、多显卡独立分组与按游戏自动切换预设。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-standard.gif" width="100%" alt="Alcor 标准网格自由拼装画布拖拽与缩放"><br>
<b>标准模式拼装</b><br>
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
<img src="docs/images/taskbar-monitor.gif" width="100%" alt="Alcor 任务栏硬件监控多种风格、底板透明度与悬停详情卡片">
</td>
<td width="48%" valign="middle">
<h3>任务栏硬件监控</h3>
<p>直接嵌入 Windows 任务栏，提供<b>标签、双排曲线、曲线、胶囊、大数字</b>五种样式（默认曲线样式，包含常用 CPU、内存、GPU、磁盘与网络读数），并配有独立的<b>编辑任务栏监控</b>三栏窗口。</p>
<ul>
<li><b>整卡拖拽与分类添加</b>：支持鼠标与触控按住完整设备卡片上下拖拽排序，多显卡自动按 <code>GPU 0 / GPU 1</code> 与型号小字区分；右侧提供图形、底板与分隔符调节及分类折叠添加列表，同样具备统一保存与未保存回退保护。</li>
<li><b>交互式任务栏偏移与副屏停靠</b>：可停靠至主屏或副屏任务栏，支持鼠标或触控直接在任务栏上拖动调整偏移位置；无曲线指标自动排成紧凑双行，底板透明度可无级调至纯透明。</li>
<li><b>悬停详情与阈值变色</b>：指针悬停弹出详情卡片，笔记本可查看充放电功率、剩余续航与电池健康度；温度或负载超限时自动变色提醒。</li>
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
<li><b>长标题优雅省略与偏移调节</b>：标题过长时优先省略歌名，保持来源软件名清晰可见；支持拖动进度条、副屏任务栏停靠及左右独立偏移调节。</li>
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
<h3>硬件录屏、即时回放与音频系统</h3>
<p>手动录屏与后台即时回放共用同一套显卡硬件编码管线，显著降低 CPU 占用；录屏中途可随时暂停与继续，回放时长支持 <code>15–600 秒</code> 自由设置并在后台导出 MP4。</p>
<ul>
<li><b>低失真音频与蓝牙防切通话</b>：麦克风捕获优先媒体角色，避免蓝牙耳机开录被强制切入低音质通话通道；采用软限幅混音与低延迟时钟漂移校正，消除爆音与长录制音画偏移。</li>
<li><b>完整音频设置与双音轨 MP4</b>：在独立折叠「音频设置」卡片内可选系统输出设备与麦克风，录制中实时调节系统声音量与麦增益（不改 Windows 外放音量），内置本地轻算力<b>降噪门限</b>、<b>人声自动闪避</b>及<b>双音轨独立保存</b>（系统声 / 麦克风分轨封装）。</li>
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
<h3>进程搜索、CPU 核心图与单应用管控</h3>
<p>增强进程浏览、规则管理与单应用网络/音频控制，配置一次即可在程序启动时自动生效。</p>
<ul>
<li><b>字段搜索补全与精选筛选</b>：进程搜索框支持结构化字段补全与「精选」视图，列表支持展示进程所属用户名；右键菜单可直接打开可视化 <b>CPU 核心图</b> 为单个进程分配核心。</li>
<li><b>独立进程规则窗口与大小核绑定</b>：提供独立的「进程规则」管理窗口，在混合架构处理器上可按性能核、能效核、低功耗核或自定义逻辑核心设置持久化规则并即时应用。</li>
<li><b>单应用静音、防火墙禁网与监听筛选</b>：进程右键可一键静音或通过 Windows 防火墙同步阻止出站与入站连接（内置系统核心进程与 Alcor 自身保护），名称旁提供 7 项可独立开关的状态标识；「连接」页支持一键筛选<b>仅看监听端口</b>与集中管理<b>已禁网程序</b>。</li>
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
<img src="docs/images/diagnostics.gif" width="100%" alt="Alcor 故障追踪、系统卡顿追踪、深度驱动排查与脱敏 ZIP 诊断包导出">
</td>
<td width="48%" valign="middle">
<h3>系统诊断：卡顿追踪、故障留存、睡眠记录与电池健康</h3>
<p>在「系统」页统一提供硬件信息、故障追踪、卡顿追踪与睡眠唤醒四大诊断视图，按需启用，关闭时保持零后台开销。</p>
<ul>
<li><b>全系统卡顿追踪（含内联波形图）</b>：自动捕获前台窗口无响应（≥ 2 秒）、显卡驱动重置（<code>TDR 4101</code>）、USB/蓝牙异常重置及深度驱动排查 <code>.sys</code> 高延迟尖峰，支持全局手动标记与展开查看卡顿波形图；开启游戏功能后自动联动逐帧游戏掉帧追踪。</li>
<li><b>故障追踪与资源泄漏监测</b>：后台循环记录温度、功耗与负载，异常重启后自动锁定现场并对比驱动/BIOS 变更；持续监测进程内存、显存、句柄与内核内存异常增长，支持导出脱敏 ZIP 诊断包（附 AI 分析提示词）。</li>
<li><b>睡眠唤醒记录与电池健康走势</b>：按需解析 Windows 睡眠/现代待机与唤醒源及每小时耗电率；笔记本在「性能 → 电池」提供概览/详情双视图，支持插电亏电提醒与长期电池健康度折线记录。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI 助手访问（MCP）</h3>
<p>在「设置 → 权限与系统」中开启本地 MCP 接入后（采用统一折叠卡片收纳配置详情），本机 AI 助手可直接读取实时硬件状态、进程信息与卡顿日志，辅助分析问题或调整监控布局。</p>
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
<h3>统一系统通知、锁定键提示与阈值预警</h3>
<p>锁定键切换、录屏回放、快捷截图、硬件预警与离电高耗电提醒统一采用轻量 Windows 11 磨砂浮窗，清晰醒目且不抢占当前窗口焦点。</p>
<ul>
<li><b>锁定键状态一目了然</b>：按下 <b>Caps Lock、Num Lock、Scroll Lock、Insert</b> 时即时显示开关状态，适合外接无指示灯键盘使用。</li>
<li><b>多通知自动顺排</b>：多条通知同时触发时自动纵向排列，同类状态在原位更新，避免相互遮挡。</li>
<li><b>全屏静默与独立硬件预警</b>：各模块均可单独设置弹出位置、停留时间与「全屏时隐藏」；「组件 → 阈值」采用折叠规范，拆分为监控读数变色与独立的 CPU/GPU 超温及高内存预警。</li>
</ul>
</td>
</tr>
</table>

---

## 更多实用细节

<table>
<tr>
<td width="33.3%" valign="top"><b>性能页硬件型号与状态栏直达</b><br>「性能」页左侧硬件列表直接展示单行硬件型号，底部状态栏读数支持单击直达对应性能子页；同步适配 NPU 及多款新一代硬件传感器。</td>
<td width="33.3%" valign="top"><b>全局快捷键冲突与占用提醒</b><br>覆盖应用显隐、桌面监控、录屏回放、静音麦、截图与卡顿标记，录入不阻塞保存，冲突或被其他软件占用时在具体行与快捷键总览中以琥珀色提示。</td>
<td width="33.3%" valign="top"><b>统一大卡片折叠与本地缓存清理</b><br>复合配置大卡片默认收起、搜索命中自动展开；在「设置 → 常规与外观」按需扫描 <code>data/</code> 下回放、故障与卡顿数据并按类清理，同时保护配置。</td>
</tr>
<tr>
<td width="33.3%" valign="top"><b>笔记本电源与续航适配</b><br>插电与电池模式自动切换采样与动画节奏，离电可暂停即时回放或休眠帧率监控；缺少传统电源计划时自动兼容 Windows 11 三档电源模式。</td>
<td width="33.3%" valign="top"><b>全面 Windows 触控适配</b><br>主窗口、列表、拖拽控件、任务栏组件、独立编辑器与悬浮窗均完整适配触屏交互，点击、长按、滑动、窗口拖拽与准星抓窗与鼠标体验一致。</td>
<td width="33.3%" valign="top"><b>配置一键导出与导入</b><br>将设置、阈值、进程规则、游戏名单、监控预设与界面偏好打包为单个文件，换机或重装系统后可快速恢复常用配置。</td>
</tr>
<tr>
<td width="33.3%" valign="top"><b>Wi-Fi 链路与内存颗粒识别</b><br>「性能 → 网络」连接 Wi-Fi 时自动展示信号强度、频段/信道、制式与收发协商速率；内存详情在可读设备上展示颗粒厂商与 XMP/EXPO 规格。</td>
<td width="33.3%" valign="top"><b>端口暴露分级标注</b><br>「连接」页按分层规则标注 TCP「对外开放 / 仅本机」与固定 UDP 端口，配合「仅看监听端口」快速排查本机开放服务。</td>
<td width="33.3%" valign="top"><b>低开销采集与按需硬件轮询</b><br>桌面与任务栏监控仅按实际显示卡片所需的硬件集合执行轮询，移除独立显卡卡片或无需求时允许硬件进入低功耗休眠。</td>
</tr>
</table>

---

## 系统要求、权限说明与默认快捷键

### 系统要求与权限边界

| 项目 | 说明 |
|---|---|
| **运行环境** | Windows 10 / Windows 11（64 位 `x86_64`），绿色便携免安装，解压即可运行 |
| **硬件录屏与回放** | 需系统具备硬件编码能力与对应显卡驱动（支持 NVIDIA NVENC、AMD AMF、Intel QSV；不含无编码单元的入门显卡） |
| **普通权限可用** | 桌面与任务栏监控及独立编辑器、免注入帧率采集、录屏/回放与音频混音、HDR 截图、任务栏音乐控制与单应用调音、常规进程/窗口控制与核心绑定、常规故障/卡顿追踪、睡眠唤醒与电池健康、只读/分级 MCP |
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
<sub>极简模式单行横条拼装面板</sub>
</td>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-replay.png" width="420" alt="Alcor 深色主题 录制与回放"><br>
<sub>录制与回放（含 3 秒倒数、音频设置与码率调节）</sub>
</td>
</tr>
<tr>
<td width="50%" align="center" valign="top">
<img src="docs/images/dark-preview-stutter.png" width="420" alt="Alcor 深色主题 系统卡顿追踪"><br>
<sub>系统页诊断与卡顿追踪</sub>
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
