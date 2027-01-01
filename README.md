# 简示

> 只在可编辑输入框的光标旁显示一个小指示标，一眼看出中 / 英 / 大写状态。

**[下载最新版](https://github.com/xzb2027/jianshi/releases/latest)** · 安装包 `Jianshi_v2027.1.1_Setup.exe` / 绿色版 `Jianshi_v2027.1.1_Portable.zip`

- **平台**：Windows 10/11 x64
- **Code signing policy**：[签名政策（CODE_SIGNING_POLICY.md）](CODE_SIGNING_POLICY.md)
- **技术栈**：Rust + Win32 原生控件 + GDI+ 分层窗口，单文件 exe
- **界面**：原生 Win32 三页签设置窗口，浅 / 深双组实时预览
- **数据**：`%APPDATA%\简示`（配置 / 日志 / 崩溃记录）

![简示设置窗口](docs/previews/settings.png)

## 这是什么

简示不弹窗、不自动切换输入法，只在真正可编辑的文本框光标旁画一个形状：用颜色 + 形状 + 聚焦环区分中文、英文、CapsLock 大写三种状态。桌面、任务栏、设置窗口、终端、PDF 阅读器和密码框里都会自动隐藏。

## 隐私与安全

- 不安装键盘钩子，不读取、不记录、不上传任何键盘输入内容。
- 不注入其他进程，不修改其他程序，不联网，不包含遥测、统计或自动更新检查。
- 全局监听仅使用 `SetWinEventHook` 监听前台窗口、焦点、光标位置和输入法状态变化，并通过 Windows UI Automation 读取焦点控件的可编辑性与光标位置；不使用 `WH_MOUSE_LL`、`WH_KEYBOARD_LL` 等低级输入钩子。
- 密码框、只读控件、桌面/任务栏、终端、PDF 阅读器、简示自身窗口和全屏程序（视频/演示/游戏）会自动隐藏；全屏时会直接跳过本轮检测，退出全屏后再恢复。
- 配置、日志和崩溃记录只保存在本机数据目录（见下方“数据目录”），不会发送到任何服务器。

## 快速开始

1. 在 [Releases](https://github.com/xzb2027/jianshi/releases/latest) 下载安装包或绿色版。
2. 安装版按向导安装；绿色版解压后直接运行 `简示.exe`。
3. 打开设置窗口调整方案、形状、颜色和显示规则；修改后点「保存」立即生效。

## 功能

- **只在可编辑输入框显示**：输入框、编辑框、记事本、浏览器/Office、Electron/富文本对话框（如 ProseMirror/contenteditable）等可编辑控件；桌面、任务栏、设置窗口、终端/控制台、PDF 阅读器、密码框、只读控件等一律隐藏（非文本控件隐藏）
- **事件驱动 + 快路径**：前台/焦点/光标事件触发 + 8ms 快路径贴合光标；UIA、IME 慢查询放在独立工作线程，不阻塞光标跟随；同一可编辑焦点内对 UIA 慢响应或单拍缺帧做短暂位置保持与防抖，避免指示标一闪而没
- **三态可辨**：默认预设「三角三态」——中文蓝色三角、英文绿色箭头、大写纯白三角 + 聚焦环（白底自动加细深灰边）
- **8 个形状**（按三态分别选择）
  - 聚焦形状：三角 `triangle`、箭头 `arrow`、燕尾 `chevron`、菱形 `diamond`、图钉 `pin`
  - 基础形状：圆形 `circle`、方形 `square`、竖条 `bar`
  - 大写状态可单独叠加聚焦环；旧版 `hexagon` → 菱形、`star` / `cross` → 三角、`ring` → 圆 + 聚焦环
- **内置 10 套完整配置方案**：三角三态（默认）、经典圆点、基础几何、海洋清风、晚霞暖彩、森林晨光、莫兰迪、极光、高对比、舒缓柔和；每套同时包含浅/深两组配色、三态形状和大写聚焦环，手动改配色或形状后自动显示「自定义」
- **浅色 / 深色双组配色**：按光标周围背景亮度自动换组（带滞回与两次确认），每态可单独调色（`ChooseColor`）、不透明度 100%–30%，不透明度下拉选「关闭」即设为 `off` 不显示该状态；任意颜色对比度不足 2.2 时自动加细描边
- **指示标尺寸**：宽度 4 / 5 / 6 / 7 / 8 / 10 / 12 / 16 px（逻辑像素，按 DPI 缩放）；长度跟随或 4–20 px；与光标重叠 0–8 px；位置下方 / 上方；水平/垂直偏移 −512~512；可勾选上下同时显示
- **显示行为**：仅可编辑输入框显示、全屏/演示时隐藏、应用规则可在「排除列表」与「白名单（仅列表内显示）」间切换并分别编辑（逗号分隔，如 `foo.exe, bar.exe`）
- **分页设置 + 统一保存/取消**：所有修改先写入草稿，点「保存」才写盘并立即生效；「取消」/ `Esc` / 关闭窗口丢弃草稿（有改动会确认）；「恢复默认」只重置草稿中的配置项（不改变开机自启状态），保存后生效
- **系统页**：开机自启、隐藏托盘图标、日志级别与配置文件路径（含「打开文件」按钮）均可在设置页修改；勾选框旁的说明文字也可直接点击切换；所有配置项都有界面入口
- **托盘与自启**：左键打开设置，右键菜单可打开设置 / 隐藏托盘 / 开关开机自启 / 打开配置 / 重载配置 / 退出；「隐藏托盘图标」和「开机自启」也只在保存后生效；隐藏托盘后再次运行 `简示.exe` 可重新打开设置

## 设置窗口

- 顶部实时预览：浅色 / 深色两块面板，各自展示中文 / 英文 / 大写三种状态的当前颜色、形状、聚焦环和光标线
- 页签 1「常用」：配置方案下拉（10 套内置方案 + 自定义）、当前方案名称与说明；启用总开关、只在可编辑输入框显示、全屏/演示时隐藏、开机自启、隐藏托盘图标
- 页签 2「外观」：浅色/深色背景组切换、大写聚焦环、中文/英文/大写三行（颜色按钮、8 形状下拉、不透明度下拉，含「关闭」）；宽度、长度、重叠、位置、水平/垂直偏移、上方同时显示
- 页签 3「高级」：应用规则（排除列表 / 白名单）与两个程序列表、日志级别、配置文件路径与「打开文件」按钮、版本信息（v2027.1.1）
- 底部固定区：恢复默认 / 取消 / 保存 + 状态提示
- 窗口按光标所在显示器的有效 DPI 缩放，并在工作区放不下时自动等比收拢，避免高缩放或小屏下选项被裁切

## 配置文件

配置文件位于 `%APPDATA%\简示\config.toml`，schema v2；首次运行自动生成。旧版配置（v1）启动时在内存中自动迁移（`hexagon`→菱形、`star`/`cross`→三角、`ring`→圆+聚焦环）；缺少 `schema_version` 但包含 v2 配置段时会按 v2 解析。配置文件解析失败时保留原文件不动并备份 `config.toml.bak`，本次先在内存中使用默认配置，避免覆盖用户的手工修改。

```toml
# 简示配置 v2（保存后自动生效，无需重启）
schema_version = 2

[general]
enabled = true
editable_only = true
hide_fullscreen = true
hide_tray_icon = false

[colors.light]
# 浅色背景组；#RRGGBB 或 #RRGGBBAA，off 表示该状态不显示
zh = "#2468C9DD"
en = "#35A55CDD"
caps = "#FFFFFFFF"

[colors.dark]
# 深色背景组；按指示标周围背景自动切换（带滞回）
zh = "#5CB3FFDD"
en = "#10A35ADD"
caps = "#FFFFFFFF"

[states.zh]
shape = "triangle"

[states.en]
shape = "arrow"

[states.caps]
shape = "triangle"
ring = true

[caret]
# preset: 内置方案标识（triangle_three / classic_dot / basic_geo / ocean / sunset / forest / morandi / aurora / high_contrast / calm）或 custom
preset = "triangle_three"
size = 6.0
height = 0.0
overlap = 2.0
position = "below"
both_vertical = false
offset_x = 0.0
offset_y = 0.0

[apps]
# mode: exclude（排除列表隐藏）或 allow_only（仅允许列表显示）
mode = "exclude"
exclude = []
allow = []

[log]
# off / error / warn / info / debug / trace；写入同目录 latest.log
level = "off"
```

说明：

- CapsLock 开启时优先使用大写状态（颜色、形状、聚焦环可取 `[states.caps]`），覆盖中英文；日文、韩文等其他键盘布局按英文状态处理。
- 颜色、形状、尺寸写错时自动回退默认值并在日志中给出警告；`position` 只支持 `below` / `above`；旧版 `left` / `right` 回退为 `below`。
- 手改配置后由托盘菜单「重载配置」生效，或在设置窗口点「保存」按标准模板重写。

## 内部延迟口径

- 统计范围：检测线程开始一拍（前台快照/分类/背景采样）并打时间戳 → 主 UI 线程完成悬浮窗位置/内容更新返回；只统计可见更新，隐藏更新不混入统计。
- 同时记录“检测线程发布 → UI 更新完成”的排队+更新耗时，日志中的 `queue_avg_us` 即该项平均值。
- 不含 DWM 合成与显示器扫描输出（物理显示端到端延迟无法由用户态软件保证）。
- 每 100 个样本在 `debug` 日志输出 `latency samples=... avg_us=... p95_us=... max_us=... over4ms=... queue_avg_us=...`，超过 4ms 记录 `latency_over4ms` 警告。
- 该指标不覆盖两次检测拍之间的等待时间（例如 UIA 异步返回、输入事件到达前的轮询间隔），不能单独等同于物理端到端延迟。

## 目录

```text
简示源码/
  VERSION.txt          版本号
  README.md            本文件
  编译指南.md          编译、打包与排错
  build.ps1            一键校验、测试、编译、打包脚本
  installer.nsi        NSIS 安装脚本
  installer-assets/    安装向导品牌图（header.bmp / welcome.bmp）
  docs/previews/       界面预览图
  assets/              图标源文件
  rust_indicator/      Rust 源码、Cargo 配置与 exe 图标资源
```

## 数据目录

| 路径 | 说明 |
| --- | --- |
| `%APPDATA%\简示\config.toml` | 配置文件 |
| `%APPDATA%\简示\latest.log` | 日志（仅 `level` 非 `off` 时写入） |
| `%APPDATA%\简示\crash.log` | 崩溃记录（发生 panic 时写入） |

## 安装与卸载

- 安装包：`简示_v2027.1.1_安装包.exe`，默认装到 `C:\Program Files\简示`（需要管理员权限）
- 全新安装默认勾选「开机自动启动」；升级安装保留用户原先的自启状态
- 可选「创建桌面快捷方式」；开始菜单与桌面快捷方式带 `--settings`，双击直接打开设置
- 绿色版：解压后直接运行 `简示.exe`；安装包与绿色版共用 `%APPDATA%\简示` 配置
- 卸载入口：设置 → 应用 → 已安装的应用，或安装目录下 `Uninstall.exe`；卸载时保留 `%APPDATA%\简示`

## 测试与验证

| 项目 | 结果 | 说明 |
| --- | --- | --- |
| 单元测试 | 31 / 31 通过 | 配置模板回环、10 套方案套用/识别/对比度、旧配置迁移、缺 schema_version 的 v2 识别、TOML 特殊字符转义、颜色解析与对比度、sanitize、8 形状几何、文字光标几何、低对比描边判定、IME 状态解析、瞬时缺帧位置保持、内置黑名单与隐藏轮询间隔 |
| 三态实机显示 | 通过 | 记事本内：中文蓝色三角、英文绿色箭头、CapsLock 纯白三角 + 聚焦环，白底带细描边，三者形状/颜色/环可区分 |
| 非输入框隐藏 | 通过 | 桌面 / 任务栏 / 设置窗口 / 非输入应用均隐藏；回到记事本输入框恢复显示 |
| 内部延迟实测 | 待复测 | 口径已修正为“检测拍开始 → UI 更新完成”且只统计可见更新，具体数值以实际 debug 日志为准 |

## 构建

见《编译指南.md》。源码根目录执行：

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1
```

只做版本与文件完整性检查：

```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1 -CheckOnly
```

## 维护说明

本项目为个人业余项目，无法及时回复反馈，敬请谅解。

## 许可证

本项目以 MIT 许可发布，详见 [LICENSE](LICENSE)。基于 [HaujetZhao/IME-Indicator](https://github.com/HaujetZhao/IME-Indicator) 精简重构，版权归原作者所有。第三方组件许可见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

## 同作者的其他开源项目

- **简表** — 轻量、离线的 Windows CSV / Excel 表格查看与编辑器：[xzb2027/jianbiao](https://github.com/xzb2027/jianbiao)
- **简账** — 本地记账与财务看板（Android 记账 + Windows 只读看板）：[xzb2027/jiancai](https://github.com/xzb2027/jiancai)
- **简记** — 轻量、完全离线的 Windows Markdown 编辑器：[xzb2027/jianji](https://github.com/xzb2027/jianji)
- **简聊** — 轻量、本地的 Windows / Android AI 对话助手：[xzb2027/jianliao](https://github.com/xzb2027/jianliao)
- **简压** — Windows 本地压缩 / 解压工具（7-Zip 内核 + WPF 界面）：[xzb2027/jianya](https://github.com/xzb2027/jianya)
- **UWF 系统保护控制台** — Windows 11 LTSC 统一写入筛选器（UWF）图形控制台：[xzb2027/uwfconsole](https://github.com/xzb2027/uwfconsole)
- **MPV配置** — 轻量、好看的 Windows mpv 播放器配置包（悬浮控制条 + 快捷键 + 音频模式）：[xzb2027/mpv-config](https://github.com/xzb2027/mpv-config)
