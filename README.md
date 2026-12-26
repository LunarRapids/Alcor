<div align="center">

<img src="resources/logo.svg" width="100" height="100" alt="Alcor 标志">

# Alcor

![Version](https://img.shields.io/badge/版本-v1.1.0-009498)
![Platform](https://img.shields.io/badge/平台-Windows%2010%20%2F%2011%20(x64)-0078D4)
![Language](https://img.shields.io/badge/原生构建-Rust%20%2B%20GPUI-dea584)
![License](https://img.shields.io/badge/开源协议-AGPL--3.0-A42E2B)

**简体中文** | [English](readme/README.en.md) | [更新日志](changelog/zh-CN.md) | [下载最新版](https://github.com/LunarRapids/Alcor/releases/latest)

</div>

<br>

Alcor 基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 深度拓展而来，把顺手的 Windows 桌面工具装进同一个轻量应用里：桌面与任务栏监控自由拼装，任务栏音乐播控与调音一步到位，硬件录屏、即时回放与 HDR 截图随时待命；锁定键切换清晰提醒，任意窗口随手置顶与调透明，进程优先级与大小核绑定自动接管；遇到蓝屏死机或游戏卡顿，还能自动留存现场数据精准排查，并支持接入本地 AI 协同管理。

<p align="center">
  <a href="#桌面悬浮监控">桌面监控</a> |
  <a href="#自由拼装画布">自由拼装</a> |
  <a href="#任务栏硬件监控">任务栏监控</a> |
  <a href="#任务栏音乐播放器">音乐播放器</a> |
  <a href="#硬件录屏与即时回放">录屏与回放</a> |
  <a href="#hdr-快捷截图">HDR 截图</a> |
  <a href="#窗口置顶与透明度控制">窗口控制</a> |
  <a href="#进程规则与核心绑定">核心绑定</a> |
  <a href="#故障与卡顿追踪">故障与卡顿排查</a> |
  <a href="#ai-助手访问">AI 助手访问</a> |
  <a href="#系统通知与锁定键提示">系统通知</a>
</p>

---

<a id="桌面悬浮监控"></a>
## 桌面悬浮监控：三种样式，磨砂或纯透明随心换

觉得传统监控软件又占地方又挡操作？Alcor 准备了**标准网格**、**极简网格**和**极简单行横条**三种样式，默认浮在最前面还带鼠标穿透，打游戏、干活都不会误点到。想换位置就在顶部点一下解锁直接拖，三种样式的位置、布局和透明度各自记住、互不串位，磨砂底板和纯透明效果随时一键切换。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-standard.gif" width="100%" alt="Alcor 桌面悬浮监控标准网格拖动与透明切换"><br>
<b>标准网格</b><br>
<sub>带标签和实时曲线，一眼看全</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-grid.gif" width="100%" alt="Alcor 桌面悬浮监控极简网格拖动与透明切换"><br>
<b>极简网格</b><br>
<sub>去掉文字只留图标和数字，清爽紧凑</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/hud-minimal-strip.gif" width="100%" alt="Alcor 桌面悬浮监控极简单行横条拖动与透明切换"><br>
<b>极简单行横条</b><br>
<sub>拉成细长一条贴在屏边，不挡画面</sub>
</td>
</tr>
</table>

- **帧率监控免注入**：自带原生 ETW 抓帧，不怕主流反作弊拦；想看帧时间、低帧率波动或图形 API，也可以顺手接上 RTSS。
- **多显卡、多方案随便切**：多张显卡按任务管理器顺序分开勾，想存几套布局就存几套，进游戏还能自动换上游戏专用预设。

---

<a id="自由拼装画布"></a>
## 自由拼装画布：像搭积木一样摆好每一块

三种监控样式都有自己的可视化画布，想看什么、放哪儿，直接上手拖就行。网格模式下卡片会自动吸附避让，拉右下角就能改大小、随时换列数；单行横条更省事，直接点上面实时预览里的任意一块硬件，右边立刻勾选指标、调好顺序。

<table>
<tr>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-standard.gif" width="100%" alt="Alcor 标准网格自由拼装画布拖拽与缩放"><br>
<b>标准网格拼装</b><br>
<sub>拖来拖去自动避让，右下角拉着改大小</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-grid.gif" width="100%" alt="Alcor 极简网格拼装画布与列数调节"><br>
<b>极简网格拼装</b><br>
<sub>自由排布小格子，列数随时换</sub>
</td>
<td width="33.3%" align="center" valign="top">
<img src="docs/images/designer-minimal-strip.gif" width="100%" alt="Alcor 单行横条实时预览点击编辑"><br>
<b>单行横条编辑</b><br>
<sub>点一下顶部预览，右边马上勾选排序</sub>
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
<p>直接嵌进 Windows 任务栏里，提供<b>标签、曲线、胶囊、大数字</b>四种好看的样式；像运行时间、剩余续航这类不需要曲线的项，还会自动排成紧凑双行，省地方又整齐。</p>
<ul>
<li><b>底板透明随便调</b>：把底板调淡甚至全透明，上面的文字和数字照样清清楚楚。</li>
<li><b>鼠标一放就看详情</b>：悬停自动弹出磨砂小卡片，笔记本还能一眼看到实时充放电功率、剩余续航和电池健康度。</li>
<li><b>副屏也能放，高温会变色</b>：想挂主屏还是副屏任务栏都行，温度或负载飙高时自动变色提醒。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>任务栏音乐播放器</h3>
<p>同样直接待在任务栏上，跟旁边的硬件监控<b>一左一右自动让位，换边也不会打架重叠</b>；没放歌时可以自动藏起来，平时也不瞎刷后台耗电。</p>
<ul>
<li><b>只调音乐软件自己的音量</b>：悬停展开播放卡片，滚轮一滚或拖滑块，就能单独调当前软件的音量，不动系统总音量。</li>
<li><b>单独把音乐切到耳机或音箱</b>：在卡片里直接把这首歌的播放器切到别的输出设备，关掉软件后自动还原回系统默认，省得下次忘切回来。</li>
<li><b>切歌拖进度都很顺手</b>：歌名再长也会乖乖省略号收尾、绝不挤掉软件名，进度条直接拖，也能单独挂去副屏任务栏。</li>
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
<p>手动录屏和后台即时回放共用显卡硬件编码，流畅不吃 CPU，录屏中途随时暂停继续，也不会打断后台回放。</p>
<ul>
<li><b>居中 3 秒纯透明倒数</b>：开录前屏幕正中干干净净倒数 3 秒，没有碍眼的白框、随系统深浅色自动换字色，成品视频里完全看不到；临时反悔按一下热键就能取消。</li>
<li><b>防录屏小计时标</b>：角落里只给你自己看的计时与暂停小标，录出来的视频干干净净。</li>
<li><b>码率内存随手调，保存不卡顿</b>：常用帧率随选，码率支持无级拖动或一键套用推荐值，存回放全程后台打包 MP4，完全不卡当前操作。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>HDR 快捷截图</h3>
<p>平时安静待机零开销，按下快捷键咔嚓一下直接存下当前屏幕的无损 PNG 大图。</p>
<ul>
<li><b>开 HDR 截图也不发灰</b>：Windows 开着 HDR 照样还原通透色彩，发给朋友不再灰蒙蒙惨白一片；需要修图也能切换保存原生 HDR 原图。</li>
<li><b>截完就能直接粘贴发图</b>：可选自动复制到剪贴板、按当前软件名字建文件夹分类存好，点一下通知条就能直达文件。</li>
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
<p>想把查资料的小窗钉在最前面，或者把游戏攻略调成半透明挂在角落？在列表里点一下，或者直接把顶部小准星拖到目标窗口上就能调。</p>
<ul>
<li><b>置顶、调透明一气呵成</b>：点一下置顶，滑块丝滑调节透明度，调完不卡不掉帧，想恢复点一下还原就行。</li>
<li><b>抓窗看一眼不打乱习惯</b>：平时关着详情面板也没事，用准星抓窗会临时弹出来给你调，关掉后照样保持收起；顶部性能读数也能随时隐藏。</li>
<li><b>不怕盖死窗口，退出自动复原</b>：置顶窗口不会把 Alcor 自己挡死，退出软件自动把改过的窗口全部还原，托盘里也随时能一键恢复。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>进程规则与混合架构核心绑定</h3>
<p>给常用游戏和软件配好一次规则，以后每次打开都会自动调好优先级、效率模式和绑核，不用反复手动改。</p>
<ul>
<li><b>大小核、X3D 都能精准安排</b>：无论是 <b>Intel 混合架构大小核</b>，还是 <b>AMD Ryzen 多 CCD / X3D / 异构核心</b>，都能把大核留给游戏、把浏览器和后台工具交给小核，分工明明白白。</li>
<li><b>自定义核心随手勾，立刻生效</b>：除了按大小核一键分配，还能展开核心列表精确勾选每个逻辑核心，并勾选立即应用到已经在跑的程序。</li>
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
<h3>故障追踪、游戏卡顿追踪与资源泄漏检测</h3>
<p>电脑突然蓝屏黑屏，或者玩游戏隔几分钟就莫名卡一下，却死活找不到原因？打开「系统」页里的追踪，平时轻悄悄记在后台，出问题一键导出诊断包就能查个明白。</p>
<ul>
<li><b>蓝屏死机留现场</b>：异常重启后自动把死机前的温度、功耗和负载记录锁存下来，还能自动比对每次开机改了啥驱动或 BIOS，顺手把蓝屏报告和系统报错一起打包。</li>
<li><b>抓出游戏掉帧元凶</b>：平时在内存里默默盯着帧时间，一掉帧就自动定格前后数据；要是还查不清，可以临时打开管理员<b>深度驱动排查</b>，直接揪出拖慢系统的具体 <code>.sys</code> 驱动。</li>
<li><b>揪出越用越卡的内存泄漏</b>：自动盯着句柄、内存、显存和内核池有没有一路暴涨，导出的 ZIP 还会自动打码隐私并附带现成的 AI 排查提示词，丢给 AI 就能帮你分析。</li>
</ul>
</td>
</tr>
<tr>
<td width="48%" valign="middle">
<h3>AI 助手访问（MCP）</h3>
<p>在「设置 → 权限与系统」里打开 <code>alcor --mcp</code>，就能让你电脑上的本地 AI 助手直接读到实时温度、进程状态和卡顿日志，帮着排查问题或调整布局。</p>
<ul>
<li><b>给多大权限你说了算</b>：「允许调整组件与媒体控制」和「允许调整进程规则与游戏名单」分开独立勾选，默认只看不改，也不开放强杀进程或停服务这类高危操作。</li>
<li><b>系统核心进程锁死保护</b>：就算开了授权，Windows 关键系统进程和 Alcor 自己也会在底层被死死保护住，不用担心 AI 手滑搞坏系统。</li>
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
<p>大小写按键提醒、录屏回放截图提示还有后台高耗电提醒，全都用上同一套轻量 Windows 11 磨砂小弹窗，干脆利落还不抢焦点。</p>
<ul>
<li><b>大小写切换一眼看清</b>：按下 <b>Caps Lock、Num Lock、Scroll Lock、Insert</b> 立刻弹出清爽小锁头和状态条，打游戏打字都不弹窗抢焦。</li>
<li><b>多条一起弹也不会叠一起</b>：同时来了好几条通知会自动上下排好队，同一类消息直接在原位更新，绝不糊成一团。</li>
<li><b>弹在哪儿、留几秒都能调</b>：每个功能都能自己选弹出位置和停留时间，进全屏游戏自动切免打扰穿透。</li>
</ul>
</td>
</tr>
</table>

---

## 更多顺手小细节

<table>
<tr>
<td width="33.3%" valign="top"><b>笔记本续航更省心</b><br>插电和用电池自动切不同的刷新节奏，拔电时还能自动暂停即时回放或让帧率监控打个盹；台式机则自动藏掉多余的电池选项。</td>
<td width="33.3%" valign="top"><b>本地空间一键看清清理</b><br>在「常规与外观」里点开就能扫描 <code>data/</code> 目录里回放缓存、故障日志和卡顿记录各占多少空间，想清哪项点哪项。</td>
<td width="33.3%" valign="top"><b>换机重装几秒复原</b><br>设置、阈值、进程规则、游戏名单、桌面监控方案和界面偏好一键打成一个文件，换电脑或重装系统导入立刻满血复活。</td>
</tr>
</table>

---

## 技术规格与支持清单

以下为客观技术规格、硬件支持范围与权限边界说明。

| 类别 | 支持范围与技术规格 | 权限与实现说明 |
|---|---|---|
| **操作系统与架构** | Windows 10（1903 及以上）/ Windows 11，仅 64 位（`x86_64`） | 绿色单文件便携运行，无额外运行时依赖 |
| **桌面与任务栏监控** | CPU、多 GPU（按任务管理器顺序独立选择）、内存、磁盘、网络、电池充放电功率与续航；标准网格、极简网格、极简单行横条；任务栏标签、曲线、胶囊、大数字样式 | 常规读数普通权限可用；部分内核温度与封装功耗传感器需按需启用特权服务；桌面监控运行时默认始终置顶 |
| **游戏帧率引擎** | 内置免注入原生 ETW 采集；可选读取 RTSS 共享内存补充帧时间、0.1% Low 与图形 API | 普通权限可用；零 DLL 注入、零游戏进程 Hook |
| **硬件录屏与即时回放** | **NVIDIA NVENC**：GTX 10 / 16、RTX 20 / 30 / 40 / 50 系列（H.264 / HEVC；RTX 40 / 50 支持 AV1；不含无编码单元的 GT 1030 / MX 系列）<br>**AMD AMF**：Radeon RX 5000 / 6000 / 7000 / 9000 及 RDNA 核显（H.264 / HEVC；RX 7000 / 9000 支持 AV1；不含无编码单元的 RX 6400 / 6500 XT）<br>**Intel QSV**：第 11 代及以上酷睿核显、锐炫 Arc A / B 系列（H.264 / HEVC；Arc 及酷睿 Ultra 支持 AV1） | 需安装含硬件编码支持的显卡驱动；支持系统声（WASAPI 回环）、麦克风混音、指定显示器、默认 3 秒透明居中倒数、防录屏角落浮标与暂停继续 |
| **快捷截图** | 无损 PNG、原生 16-bit HDR PNG（含 cICP 元数据）与自动色调映射、剪贴板写入、按前台应用分目录保存 | 零常驻后台轮询，仅在触发热键时执行单帧抓取 |
| **任务栏媒体与音频** | Windows SMTC 播放控制、副屏停靠、同屏自动左右避让、悬停卡片调节当前播放应用独立音量与切换单应用音频输出设备 | Core Audio 仅在卡片展开时按需查询，未展开时不驻留；单应用输出路由在应用退出或 Alcor 退出时自动恢复默认 |
| **窗口控制与进程规则** | 外部窗口置顶、20%–100% 无级不透明度与三层防遮挡；支持 Intel 12 代+ 混合架构、AMD Ryzen 多 CCD / X3D / 异构核心绑定、自定义逻辑核心、优先级与效率模式 | 普通权限可操作同权限进程与窗口；控制管理员进程需管理员权限 |
| **故障追踪、卡顿追踪与泄漏检测** | 循环硬件采样、异常重启现场锁定、开机配置对比、内存环形帧时间捕捉、句柄/内存/显存/非分页池（Top 5 驱动池标签）泄漏检测与脱敏 ZIP 诊断包导出 | 常规追踪普通权限可用；深度驱动排查（内核 DPC/ISR 延迟追踪与 `.sys` 归因）需管理员权限 |
| **本地遥测与 MCP** | 只读共享内存遥测接口（`Local\AlcorTelemetryV1`）；本地 `alcor --mcp` 协议接口，含只读诊断与两级独立配置授权 | 均默认关闭需手动启用；后端硬编码禁止修改 Windows 核心进程与 Alcor 自身 |

### 默认快捷键（均可在界面内自定义或清空）

| 功能 | 默认快捷键 | 说明 |
|---|---|---|
| 显示 / 隐藏桌面监控 | <kbd>Ctrl</kbd> + <kbd>I</kbd> | 全局切换桌面悬浮监控可见性 |
| 开始 / 停止屏幕录制 | <kbd>Ctrl</kbd> + <kbd>F9</kbd> | 启动前默认开启 3 秒居中透明倒数，倒数中再按可取消 |
| 暂停 / 继续屏幕录制 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F9</kbd> | 仅在手动屏幕录制进行中生效 |
| 开启 / 关闭即时回放 | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F10</kbd> | 可配合按游戏自动启停与离电策略 |
| 保存即时回放片段 | <kbd>Ctrl</kbd> + <kbd>F10</kbd> | 后台全异步封装 MP4 |
| 快捷截图 | <kbd>Ctrl</kbd> + <kbd>F11</kbd> | 默认自动色调映射无损 PNG，可切换保留原生 16-bit HDR |
| 手动标记卡顿 / 标记进入游戏 | `未绑定` | 默认留空，可在「系统 → 游戏卡顿追踪」中按需绑定 |

### 出厂默认参数

| 模块 | 出厂默认设置 |
|---|---|
| **桌面监控** | 默认始终置顶并锁定鼠标穿透；画布初始 `12` 列（横向可扩展至 `32` 列），三套样式独立记忆位置与透明度 |
| **录制与即时回放** | 默认关闭；`60 FPS`、原生分辨率、自动码率、录制系统声、不录麦克风、开启 3 秒居中透明倒数与右上角防录屏浮标；即时回放默认缓冲 `300 秒`、内存预算 `1024 MB`、硬盘切片 `3 秒` |
| **快捷截图** | 默认启用自动色调映射为标准色彩（无损 PNG），按快捷键时单帧抓取 |
| **窗口控制** | 不透明度可调范围 `20%–100%`，退出程序自动还原已修改窗口 |
| **系统通知与锁定键** | 各功能通知条默认停留 `2.0 s`、位置为顶部居中；锁定键提示默认位于底部居中 |
| **故障与游戏卡顿追踪** | 均默认关闭；故障追踪默认采样间隔 `2 秒`、循环缓存上限 `128 MB`；游戏卡顿追踪默认触发阈值 `80 ms`，深度驱动排查默认单次采样 `30 分钟` |
| **MCP 与本地遥测** | 均默认关闭；开启 MCP 后默认仅只读，两级写入授权开关均默认关闭 |

---

## 部署、目录规范与卸载

从 [Releases](https://github.com/LunarRapids/Alcor/releases/latest) 下载便携压缩包并解压至任意具备写入权限的目录，运行 `alcor.exe` 即可使用。全部配置、缓存与追踪记录统一保存在程序同级的 `data/` 目录内。

```text
Alcor-x64/
├── alcor.exe               # 主程序（支持应用内更新）
├── uninstall-alcor.bat     # 彻底清理脚本（移除自启、特权服务、任务管理器替换、ETW 会话及本地数据）
└── data/
    ├── settings.json       # 设置、预设、进程规则与游戏识别名单
    ├── preferences.json    # 界面列宽、排序与窗口偏好
    ├── cache/              # 即时回放硬盘切片与临时打包中转
    ├── fault-trace/        # 故障追踪循环日志、心跳、配置快照与已锁定异常现场
    └── stutter-trace/      # 游戏卡顿追踪按游戏归档的事件与深度排查记录
```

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
<summary>从源码构建（面向开发者）</summary>
<br>

环境要求：Windows 10 / 11 x64、Rust 1.85+（`stable-x86_64-pc-windows-msvc` 工具链）与 Node.js。

```powershell
git clone https://github.com/LunarRapids/Alcor.git
cd Alcor
node scripts/build.mjs
```

生成的发布版可执行程序位于 `target\release\alcor.exe`。

</details>

---

## 开源致谢与许可证

- 本项目基于开源项目 [Argus](https://github.com/Ray-lea/Argus) 深度拓展而来。
- 任务栏媒体悬浮卡片的设计参考了开源项目 [FluentFlyout](https://github.com/unchihugo/FluentFlyout)。
- 遵循 **GNU Affero General Public License v3.0 or later（AGPL-3.0-or-later）** 协议开源，完整许可证见 [LICENSE](LICENSE)，第三方依赖声明见 [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt)。
