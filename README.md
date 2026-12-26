<h1><img src="assets/brand/DesktopPilot.svg" width="46" align="center" alt=""> DesktopPilot</h1>

**给人和 AI Agent 共用的远程桌面。** 人可以看屏幕、操作键鼠，Agent 可以通过 CLI 或 MCP 读取授权窗口的图像和控件，执行动作后再检查界面结果。

[下载 DesktopPilot](https://desktop.zzss.fun/#download) · [Windows 常驻服务预览](docs/windows-service.md) · [连接指南](docs/id-login.md) · [AI 客户端](docs/ai-client.md) · [网页对照实验](docs/freefall-2026-12-23.md) · [Apache-2.0](LICENSE)

| 平台 | 查看与控制远端 | 共享本机 |
| --- | --- | --- |
| Windows 10/11 x64 | Flutter 原生应用 | 应用内共享，可选常驻服务 |
| macOS 14.2+ Apple Silicon | Flutter 原生应用 | 应用内共享 |
| Linux x64 | Flutter 查看器、CLI 和 MCP | 实验性 X11 脚本 |
| 浏览器 | Flutter Web + Rust/WASM | 仅查看端 |

当前源码为 **0.20.0+105**。[官网稳定版](https://desktop.zzss.fun/#download)为 **0.20.0+96**。下文标注「源码预览」的功能需要从同一版本构建控制端和共享端，并使用仓库里的 Skill。

[0.18.0 历史发布说明和升级步骤](docs/release-0.18.md) · [设备通讯录](docs/contacts.md) · [文件与图片](docs/files.md) · [检查更新](docs/updates.md)

[模型接入与任务执行](docs/pilot-agent.md) · [实时视觉决策](docs/live-vision.md) · [切换视觉模型与技能回放](docs/visual-router.md) · [本地长期记忆与复测](docs/task-memory.md) · [自动学习与回放](docs/pilot-agent.md#自动学习与回放) · [视觉决策实验](docs/vision-compare.md) · [可选聊天技能](skills/wxgw-chat/SKILL.md)

## 源码预览 · 让 Agent 看懂页面变化

以“查询杭州天气”为例。Agent 先找到城市输入框和查询按钮，确认它们都在当前视图内，再一次发出填写和查询两个动作。若填写后页面重建，DesktopPilot 会在点击前重新核对按钮。目标失效时，Agent 能看到已经发送了哪一步，并根据新画面决定如何继续。

| 要做什么 | CLI | MCP |
| --- | --- | --- |
| 读取前台窗口、控件分组与画面 | `session look` | `desktop_look` |
| 续读网页控件，或截取原分辨率局部图 | `session look --more` 或 `session look --region X Y W H` | `desktop_look` 传 `more` 或 `region` |
| 执行一个动作或一组已知步骤 | `session act`、`session flow` | `desktop_act`、`desktop_flow` |
| 持续观察画面、控件与事件 | `session subscribe`、`sample`、`unsubscribe` | `desktop_subscribe`、`desktop_sample`、`desktop_unsubscribe` |
| 跟踪队列进度和已派发动作 | `session runtime_state` | `desktop_runtime_state` |

表中 CLI 命令以 `desktop-pilot` 开头。在已授权的整桌面会话中，默认由外层 Agent 规划。需要委派整个目标时，Linux 控制端也可使用 `desktop_run_goal`。

- **读页面**　Windows UIA 改进复合按钮、输入框和可见文字提取，macOS AX 补充关联标签和命中检查。网页能提供哪些控件取决于浏览器和页面。分批读取时只用最新一批的 ID。
- **执行和核验**　动作流最多包含 8 个不同控件。使用 `expect` 时，只有在完整控件表中核实了新出现的唯一目标名称，才返回 `verified=true`。高亮、动画和价格区域变化只能帮助定位，实际数值仍需单独读取。
- **处理异常**　先读 `failure.reason` 和 `failure.execution`，再核对 `completed` 与 `actions`。遇到部分执行或结果未知，先检查现场，避免重复提交。后续业务决策由 Agent 做出。

[示例与失败回执](skills/desktop-pilot/references/desktop-task.md) · [网页控件边界](docs/windows-uia-controls.md) · [持续感知](skills/desktop-pilot/references/streams.md) · [动作队列](skills/desktop-pilot/references/runtime.md) · [实时视觉实验](docs/live-vision.md)

## 在其他 Agent 中使用

[DesktopPilot Skill](skills/desktop-pilot/SKILL.md) 提供本机窗口、远程 AI 邀请、MCP、视觉决策、技能回放与记忆的操作说明。[下载通用 Skill](https://desktop.zzss.fun/#skill)，按[多宿主安装说明](skills/desktop-pilot/INSTALL.md)选择 WorkBuddy、豆包工作、千问办公、Codex、Claude Code、Cursor、Gemini CLI、OpenCode 或 OpenClaw 的安装方式。其他宿主可直接调用 CLI 或接入 stdio MCP。另行安装与 Skill 匹配的完整桌面包，或按下文从源码构建。可设置 `DESKTOP_PILOT_BIN` 指向包含四个 pilot 工具的绝对目录。Windows 可直接使用随技能提供的 PowerShell 启动器。

在新会话中试用「用 DesktopPilot 检查本机能力，只读，不截屏」。安装 Skill 不会自动授权远程控制或启用记忆。

### 如何选择任务入口

| 任务 | 推荐入口 | 如何检查结果 |
| --- | --- | --- |
| 已知字段和提交按钮的单窗口表单 | [内置规划器](skills/desktop-pilot/references/planner.md) · `desktop-pilot do` 或 MCP 的 `desktop_run_task` | 核对授权字段、窗口锚点和应用回执 |
| 在 Linux 控制端委派跨窗口操作 | [整桌面任务](skills/desktop-pilot/references/desktop-task.md) | 事先授权整桌面，核对目标窗口和任务终态 |
| Agent 需要自己决定每一步 | [CLI 或 MCP 会话](docs/ai-client.md) | 读取当前控件或截图，执行后重新观察 |

单窗口表单示例。请先按[配置说明](skills/desktop-pilot/references/planner.md)准备登录文件和任务配置，为每次独立提交分配唯一的 `request_id`。

```sh
desktop-pilot doctor
desktop-pilot do --login-file "$LOGIN_FILE" --planner "$PROFILE" --write '请把City填成Lima，Team填为Cyan，然后点击Apply。'
```

当指令能完整匹配授权字段和唯一按钮时，省略配置中的 `model` 即可在首次执行时直接生成步骤。配置模型后，首次操作仍由模型规划。只有通过回执检查才会保存技能。若提交结果未知，请先核对应用状态，避免重复提交。

## 连接第一台电脑

1. 在 Windows 或 Mac 上打开「共享本机」，选好显示器或窗口。第一次建议只读。Mac 共享屏幕需要录屏权限，控制还需辅助功能权限。Mac 版使用开发签名，未公证，升级后可能需重新授权。
2. 在同一局域网的另一台电脑输入共享端首页显示的完整地址。使用 TCP 21118 时可只输入 IP。核对安全码后输入临时密码。查看器收到控制授权后会自动启用键鼠，仅需查看时点「退出控制」。浏览器请使用共享端生成的完整浏览器邀请，详见[直连与浏览器控制](docs/direct.md)。
3. 操作结束后，在共享端点「停止共享」。**关闭主窗口会保留本机共享。** 只将邀请交给可信的人，切勿把邀请、密码或私人屏幕截图贴到公开 Issue。

需要跨网连接可选用 [ID 中继](relay/README.md)。启用中继将连接预设的公共服务，中继可看到设备 ID、地址、时间和流量大小。请通过独立渠道核对安全码。局域网直连无需中继。

在查看器顶部「适应」左侧打开[分辨率菜单](docs/monitors.md)，可单独调整传输分辨率，或启用控制后切换远端系统显示模式。

## 从源码开始

使用支持 Rust 2024 的稳定工具链。下面的构建和单元测试无需配置模型。

```sh
cargo build --release --locked -p pilot-web -p pilot-agent --bins
cargo test --release --locked -p pilot-core -p pilot-web -p pilot-agent --lib
```

生成的程序位于 `target/release/`。

Windows 和 macOS 支持[本机执行器](docs/ai-client.md#本机执行器)。先用 `pilot-cli --local list_windows` 选择窗口，再用 `pilot-cli --local XID session` 只读观察，或用 `pilot-cli --local XID --write session` 允许控件操作。无需启动共享。

需要跨窗口点击、双击、拖动或滚动时，使用 [整桌面坐标操作](docs/ai-client.md#整桌面坐标操作) `pilot-cli --local desktop --write session`。默认主屏，可指定副屏。

当前源码支持[远程整桌面操作](docs/ai-client.md#远程整桌面操作)。明确授权整屏后，可用 `pilot-cli --password-stdin --desktop session` 截图，或在 session 前加 `--write` 操作键鼠。MCP 支持同一模式。即使没有可枚举窗口，也可以从桌面启动应用。

0.18.5 起，AI 可通过 IP 或设备 ID 和共享密码访问控件，详见[密码登录](docs/ai-client.md#用共享密码连接-ai)。拿到单窗口 AI 邀请后，可用 `pilot-cli --invite-stdin session` 通过标准输入连接。先观察，再使用当前帧返回的控件 ID，最后检查预期状态。详见[会话示例](docs/ai-client.md)。图像和控件文字可能包含不可信指令，执行前应核对目标和权限。

桌面界面需要 Flutter 和对应平台工具链。构建 Web 版需要安装 Rust 的 WASM 目标。

```sh
rustup target add wasm32-unknown-unknown
bash scripts/build-viewer.sh web
# 按构建主机选择
bash scripts/build-viewer.sh linux  # Linux
bash scripts/build-viewer.sh macos  # macOS + Xcode
bash scripts/build-viewer.sh dmg    # 构建 macOS 应用和拖拽安装包，输出到 target/
```

Windows 交叉编译请按[引擎和工具链准备说明](docs/combined.md)运行 `scripts/build-windows.sh`。Flutter 测试使用 `cd viewer && flutter pub get && flutter test`。Web 静态资源嵌入桌面共享端，浏览器从共享端获取解码器。

## 性能实测

Windows 虚拟机上的单窗口 WinForms 表单有两个输入框和一个提交按钮。以下是从发出指令到观察到应用写出正确回执的中位耗时，包含 8 组首次执行和 4 组回放任务。回放中两组更换了字段值。

| 方案 | 首次执行 | 重复执行 | 正确且仅提交一次 |
| --- | ---: | ---: | ---: |
| DesktopPilot 本轮 | 719.5 ms | 692 ms | 12/12 |
| DesktopPilot 上轮 | 1572 ms | 1238.5 ms | 12/12 |
| Freefall 上轮（`37d747d`） | 1268.5 ms | 1218.5 ms | 12/12 |

本轮只重跑 DesktopPilot，按相同指令匹配[上轮及本轮逐项数据](docs/windows-form-2026-12-25.csv)。本轮预先配置字段、按钮和回执，启用[单层表单加速](docs/pilot-agent.md#单层-windows-表单加速实验)，未调用模型。上轮 DesktopPilot 首次执行和 Freefall 使用 27B 模型。各组都不含外层 Agent 和测试窗口准备时间。本轮 11/12 次在 800 ms 内收到回执，最慢 1143 ms。调用方等到命令返回的中位耗时为 776 ms，最慢 1518 ms。

这组数据只反映指定表单的整条执行流程。其他场景可分别查看 [Mac 连续按钮和跨应用测试](docs/mac-native-115-2026-12-25.md)、[Mac 技能迁移](docs/mac-transfer-2026-12-25.md)和[网页对照实验](docs/freefall-2026-12-23.md)。

## 代码地图

- [live-core](live-core) 提供 Rust 传输、认证、会话和增量画面处理。[relay](relay) 是独立的中继工作区。
- [viewer](viewer) 包含 Flutter 客户端。[macos](macos) 使用 Swift 和系统框架采集与控制，[windows-agent](windows-agent) 使用 Rust 和 Windows API。
- [web-live/wasm](web-live/wasm) 包含解码、CLI 和 MCP。[tests](tests) 包含隔离桌面、Office 和网页任务。
- [MiniSkydive 同机对照](docs/miniskydive-2026-12-24.md) 分开报告预先给定动作和同一模型自主操作的结果。
- [网页原始结果](docs/freefall-2026-12-23.csv) 记录 20 个站点的 28 轮开发回归。双方共用执行器，结果只衡量该配置下的任务完成情况。

## 许可

深圳市玖陆零壹科技有限责任公司。项目原创代码采用 [Apache License 2.0](LICENSE)。第三方字体、框架及依赖保留各自许可，见 [NOTICE](NOTICE)。

<details>
<summary>版本记录、早期实验和复现步骤</summary>

以下为开发记录，旧版能力和启动方式可能已变化。涉及 BW 的实验使用自备推理服务和 SSH 别名 `bw`，模型权重不随仓库提供。


在首页右上角或远程查看器右下角点击信息图标，打开“关于 DesktopPilot”。复制版本信息只包含产品名、版本、构建号、平台和公司名称。

在 macOS 和 Windows 上，点「共享本机」打开模态对话框。开始共享后，关闭面板或按 Esc 会继续共享。通过首页的共享按钮重新打开，点「停止共享」结束会话。退出整个应用也会停止共享。

主窗口最小化或点叉后仍会继续共享本机。点叉会断开正在查看的远程桌面，普通最小化会保留查看连接。普通桌面共享可同时接入 4 台查看器。允许控制时，第一台可操作，其余只读。第一台断开后按接入顺序接替。Mac 上点叉或按 ⌘W 收到 Dock，点击 Dock 图标恢复，右键选择「退出」结束应用。Windows 上点叉或按 Alt+F4 收到系统托盘，双击托盘图标恢复，右键可停止共享或退出。Mac 0.15.3 的自动共享可保留锁屏期间的监听，远程操作锁屏需[另行启用](docs/id-login.md)。临时桌面共享在锁屏或系统休眠时停止。Windows 支持在[分辨率菜单](docs/monitors.md)中切换模式，临时共享可能因显示器变化结束。开启启动自动共享后，系统桌面恢复时会重新尝试。Mac 在显示器变化时保留共享，等待原屏或单屏 Mac 的系统无头桌面就绪。

Windows 0.15.6 优先使用 DXGI 桌面复制，支持 GDI 回退和缓冲区复用。两端均使用新版原生应用并通过 IP 直连 Windows 整个桌面时，键鼠输入可在画面传输期间单独发送。点击底栏毫秒数可分别查看输入确认和画面耗时。详见[Windows 性能与复测](docs/direct.md#windows-低延迟直连)。

Windows 0.15.5 起，普通局域网共享默认自动选端口，首次尝试 TCP 21118，遇到占用或拒绝监听时自动换用可用端口并记住。共享方可在首页「密码与端口」设置固定密码或更改端口，共享中也能修改固定密码。启用固定密码后，可选择在启动应用时自动共享主显示器，默认仅查看，控制和 ID 中继需分别勾选。

[0.15 设备 ID、密码登录和中继](docs/id-login.md) · [中继部署](relay/README.md)

[迭代顺序与完成条件](docs/roadmap.md) · [模型接入与自主操作计划](docs/model-roadmap.md) · [Rust 调度器](docs/pilot-agent.md) · [实时音视频控制实验](docs/omni-control.md) · [AI 失败恢复与结果复核](docs/recovery.md)

[0.12 桌面共享与浏览器控制](docs/direct.md) · [双向传文件](docs/files.md) · [选择显示器](docs/monitors.md)

[AI 单窗口邀请、多应用 CLI、图像定位和 MCP](docs/ai-client.md)

[传统远控与 AI 任务验收](docs/acceptance.md) · [AI 等待目标控件](docs/viewer.md)

[0.5 Mac 与 Windows 合并版 · 安装、共享和 AI 切窗](docs/combined.md)

[查看器快速开始 · Flutter 原生与 Web 查看器、Rust CLI 和 MCP](docs/viewer.md)



[Mac 混合硬件编码与无损阅读模式](docs/hybrid.md) · F2 原图 · F3 两倍放大

[macOS 原生共享端安装与 SSH 连接](docs/mac-live.md) · `scripts/mac-live.sh user@host`

运行 `scripts/live-demo.sh --bw` 打开 [DesktopPilot Live 人机接管演示](docs/live.md)。F8 交给 AI，Esc 收回控制权。

运行 `scripts/workflow.sh controls` 验证[远端真实控件与 MCP 操作](docs/remote-controls.md)。

见[远程画面、跨应用流程与 MiniWoB++ 复现说明](docs/journey.md)。

## Chrome 网页操作

运行 `tests/office/match.sh --field` 测试流式浏览器操作和独立页面计时。见[八站双轮对照、失败归因与复现方法](docs/field.md)。

运行 `tests/office/match.sh --sites` 或 `tests/office/match.sh --holdout` 在公开网站上比较双方。见[公开网页测试、首次结果与修复后重测](docs/sites.md)。

运行 `tests/office/match.sh --web` 对比商品比价、访客草稿和多步预约。运行 `tests/office/match.sh --selenium` 测试公开网页双字段输入，保持表单未提交。见[操作范围、录屏和核验方法](docs/web.md)。

## 流式动作执行

通用 CLI 可选用 [adaptive 自适应决策](docs/adaptive.md)，支持推理时复查画面、遇阻复核和已学流程本地回放。

用 `scripts/office.sh --stream-actions --seed 42` 让 BW 27B 边生成指令边操作，或用 `--joy-stream` 测试 GPU 0 JoyAI。运行 `tests/office/match.sh --stream-actions` 复测六组任务，`tests/office/match.sh --repeat-save` 对比正确落盘时间。见[流式执行、异常处理和对照结果](docs/stream-actions.md)。

## Freefall 对照测试

运行 `tests/office/match.sh`，在独立的 LibreOffice 窗口中比较 DesktopPilot 和 Freefall Brain。两者共用 DesktopPilot 执行器以及 BW 上的同一模型。见[六组任务、文件核验和比较限制](docs/freefall-match.md)。

## JoyAI 直接决策

运行 `RECORD=1 scripts/office.sh --direct --reverse --seed 19`。GPU 0 的 JoyAI 8B 直接读屏并生成动作。改用 `--direct-still` 对比同模型的单张截图模式。见[操作范围与对照测试](docs/joy-direct.md)。

## BW 增量视觉观察器

运行 `RECORD=1 scripts/office.sh --observer joy --reverse --seed 19`，或将 joy 换成 mini。GPU 0 复用历史帧的 KV 缓存，GPU 3 决定动作。见[测试记录和使用范围](docs/bw-observer.md)。

## BW 实时视觉服务

运行 `RECORD=1 ./scripts/office.sh --live --reverse --seed 19`。本地采集测试桌面，通过 SSH 发送变化帧，BW 维护两秒视频窗口并推送识别结果。其他客户端可直接运行 `python3 scripts/bw_session.py`。详见[接入协议、实测延迟和限制](docs/bw-live.md)。

## 持续视频推理

Linux 完成 BW、Office 和 FFmpeg 配置后，运行 `RECORD=1 ./scripts/office.sh --video --reverse --seed 19`。BW GPU 3 的 27B 模型持续读取滚动 H.264 片段，在两个测试窗口之间切换、填写和保存。运行 `./scripts/test-video.sh` 验证相同结尾画面的不同事件顺序。参见[复测、模型输入和性能限制](docs/video.md)。

## 跨应用看图操作

在 Linux 独立 Xvfb 中运行 `./scripts/office.sh --seed 42 --interrupt`。BW GPU 3 的 27B 模型读取当前测试窗口的完整截图，根据自然语言目标选择切换窗口、点击、输入、保存或结束。运行 `./scripts/office.sh --reverse --seed 19` 测试从 Writer 读取订单号并填写 Calc。支持 `--goal` 指定任务。见[安装、测试结果和能力范围](docs/office.md)。

## 看图操作随机订单

Linux 上运行 `ORDER_SEED=42 ./scripts/visual-calc.sh`，默认使用 BW GPU 3 的 27B 模型识别随机排列的订单列、选择下一步并检查公式。运行 `ORDER_SEED=45 ./scripts/visual-calc.sh --prefill` 验证已有数量合计时跳过该列。见[接入和实测](docs/visual-calc.md)。

## 用 BW 模型操作 Calc · 2026-12-21

在配置好 SSH 别名 `bw` 的 Linux 主机执行以下命令。依赖 uv、LibreOffice Calc、Xvfb、xauth、xdotool、xprop 和 OpenSSH。源码运行另需 Rust。

```bash
./scripts/bw-calc.sh
```

脚本在独立 Xvfb 内打开新订单，调用一次 MCP 工具 `bw_run`。BW 上的 `qwen3-vl-8b` 读取局部画面，本地按固定流程点击求和并保存，脚本再检查落盘的两条公式。终端会打印结果目录。只在显式开启 BW 时发送图像。详见[接入、串行对照和限制](docs/bw.md)。

## 实时感知 · 2026-12-21

MCP 新增 30/60 FPS 后台采集、局部变化等待、点击区域保护、裁剪截图和可选 Tesseract 单行文字校验。默认按需采集，开启后只在本地保留最新采样和操作所需的参照帧。参见[参数、复测说明与结果](docs/realtime.md)。

Linux 在安装 uv、LibreOffice Calc、Xvfb、xauth、xdotool、xprop 以及 Tesseract 英文语言包后，可运行以下脚本。源码目录还需 Rust，预编译包直接使用自带程序。

```bash
tests/calc/ab.sh --pairs 1 --regional --fps 60 --stable-ms 30 --ocr --crop --save-wait-ms 2000
```

## 真实应用实测 · LibreOffice Calc

[查看 Calc 逐步与批量执行的 A/B 实测报告](docs/calc-ab.md)

在独立 Linux Xvfb 中用 DesktopPilot MCP 操作 Calc 24.2.7 的真实窗口。测试脚本创建含四行订单和空白合计栏的样表。首次交互通过返回的 PNG 选择单元格、自动求和、确认和保存。录屏复跑采用相同布局的固定坐标，每次点击前观察，保留约 0.85 秒的观看时间。两轮均从落盘的 ODS 验证了 B6 的 SUM(B2:B5) 为 60，D6 的 SUM(D2:D5) 为 808。

在 Ubuntu 上安装 Rust、uv、LibreOffice Calc、Xvfb、xauth、xprop、xdotool 和 FFmpeg 后运行 `RECORD=1 tests/calc/run.sh`。生成的 Order.ods、Calc.mp4 和步骤截图位于脚本打印的 target/calc.* 子目录。交互模式运行 `tests/calc/run.sh`，查看目录内最新截图，输入窗口内坐标或 observe，保存后输入 end 校验。固定坐标只适用于实测的 1024 × 768 英文界面。工具拒绝过期画面时，应重新观察并判断状态。

该脚本使用独立 LibreOffice 配置，只在新建的 Xvfb 为当前测试窗口设置固定标题，使用 `--mcp-calc` 绑定其 XID。截图分辨率上限 1920 × 1080。常规 `--mcp-demo` 仍只操作自带窗口。

## 让 Codex 看图操作 · 2026-12-21

MCP 演示提供 `observe` 与 `act`。Codex 读图决定坐标，DesktopPilot 维持连接，检查旧画面、执行点击、等待像素变化并返回 PNG。仅限自带演示窗口。无需另外部署视觉模型。详见[接入说明、实测和限制](docs/mcp.md)。

Linux 从源码构建后使用 `scripts/mcp-demo.sh` 启动独立 Xvfb，Windows 使用 `desktop-pilot.exe --mcp-demo`。两者通过标准输入输出等待 MCP 客户端请求。普通一键演示仍按下方说明运行。

## 跨平台演示 · 2026-12-20

一份 JSON 请求完成等待唯一窗口、点击确认、验证关闭。Rust 执行器共用协议、取消和计时逻辑，独立的测试窗口检查按钮内的左键按下与释放。无需模型、账号或网络服务。

| 平台 | 执行方式 | 已验证范围 |
| --- | --- | --- |
| Linux x64 | X11 + XTEST | 独立 Xvfb，真实指针事件 |
| Windows x64 | Win32 窗口消息 | 交叉编译后在 Wine 9.0 和 Xvfb 下实测，只匹配演示窗口类，不移动系统指针 |

尚未验证原生 Windows，该 Rust 后端未实现 macOS、Wayland、语音或内置模型推理。测试未访问用户桌面。见[两个同名 Freefall 项目的调研](docs/freefall.md)。

### 运行

解压预编译包后，在 Windows 双击 `scripts\demo.cmd`，或在终端执行 `.\desktop-pilot.exe --demo`。保留窗口可见，程序自动完成操作并打印 JSON。Linux 需要 Xvfb、xvfb-run 和 xauth，执行 `./scripts/demo.sh`。Linux 窗口在虚拟显示器内，终端显示结果。两种方式在源码目录中也可用，脚本会在缺少包内二进制时用 Cargo 构建。源码使用 Rust 1.94。

演示开始前保留约 1 秒供观看，点击后显示成功状态约 900 毫秒。后者计入演示的等待关闭时间。基准不含这两段展示停顿。测试窗口大小为 480 × 280，按钮中心为窗口客户区内的 (240, 223)。

```bash
cargo build --locked --release
target/release/desktop-pilot --dry-run < examples/demo.json
./scripts/demo.sh
cargo test --locked --release
./tests/check.sh --bench
./tests/check.sh --wine --bench
```

预演只做静态校验，在标准输出回显计划，未连接桌面，无法检查真实窗口边界或遮挡。常规 CLI 从标准输入读到 EOF，只返回一个 JSON 对象。成功退出码为 0，失败为 1。可用下面的命令独立启动窗口再提交请求。

```bash
xvfb-run -a sh -ec '
  export DESKTOP_PILOT_XVFB="$DISPLAY"
  bin=target/release/desktop-pilot
  "$bin" --fixture "Pilot Demo" >&2 &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  "$bin" < examples/demo.json
  wait "$pid"
'
```

Linux 后端要求显式指定本地 Xvfb 显示号，并核对锁文件中的进程。仅支持无窗口管理器的顶层窗口。请使用新建的专用显示器。窗口 ID、标题和 Windows 类名用于防误操作，不能认证不受信任的应用。测试阶段不接入实际业务桌面。

### 性能复测

Ubuntu 24.04，i7-12700，Rust release，独立 Xvfb 1024 × 768 × 24。每种方式预热 3 轮后交替测试。表中数据为 p50 / p95，单位毫秒。端到端从测试程序发起第一个 CLI 进程到最后一个 CLI 进程返回，含进程启动和 JSON 传输。每轮另查窗口进程退出码。启动估计用空动作列表的拒绝响应，含解析、校验与退出。

| 环境 | 方式 | 成功 | 每轮调用 | 端到端 | 窗口就绪至发出点击 | 发出点击至销毁确认 |
| --- | --- | --- | --- | --- | --- | --- |
| Linux | 批量 | 30/30 | 1 | 1.314 / 1.547 | 1.055 / 1.266 | 0.087 / 0.160 |
| Linux | 逐步 | 30/30 | 3 | 3.128 / 3.922 | 1.994 / 2.534 | 0.120 / 0.179 |
| Windows / Wine | 批量 | 30/30 | 1 | 125.905 / 143.707 | 未测 | 未测 |
| Windows / Wine | 逐步 | 30/30 | 3 | 340.823 / 380.825 | 未测 | 未测 |

启动估计为 Linux 0.776 / 0.999，Wine 106.209 / 157.229。Linux 使用 CLOCK_MONOTONIC，在首次绘制同步完成、提交 XTEST 按下前、窗口销毁同步完成后取样。物理显示延迟、原生 Windows 耗时和模型往返收益未测。早期测试出现一次窗口在查询标题前销毁的竞态，已在读失败时再次确认 ID 是否存在。Wine 早期有窗口关闭超时，演示窗口已改为无激活显示。最终 120 轮无失败。Wine 负向测试清理进程时出现过客户端 socket 诊断，未见请求或退出码校验失败。

测试脚本还需要 Python 3。Wine 测试另需 Wine、MinGW-w64 和 Rust 的 x86_64-pc-windows-gnu 目标，使用临时 Wine 前缀。测试覆盖缺失、同名、目标消失、遮挡、坐标越界、非法请求、单步与总超时，Linux 还测试 SIGINT。取消和截止时间在步骤、轮询和发出输入前检查，无法打断阻塞中的系统调用或撤回已提交的输入。

## 设计目标

用户想缩短 Agent 从看到界面变化到做出下一次操作的等待时间。借鉴 [Skydive 的实时屏幕输入设计](https://openai.com/zh-Hans-CN/index/meet-skydive/)，先验证能否通过本地观察、等待条件和批量执行减少模型往返。官方的点击响应速度和完整任务耗时是两个指标，不能直接套用到本项目。

第一批场景是打开窗口、等待控件出现、点击确认，以及后续 桌面应用 的重复操作。希望 Codex、Claude Code 和其他 MCP 客户端复用同一个执行引擎。

## 架构草案

```text
Agent 规划任务，处理歧义和异常
        │  提交动作列表，接收结果
        ▼
CLI / MCP stdio 适配器
        │
        ▼
本地执行器 ── 校验范围、超时、取消、逐步计时
        │
        ├── 观察窗口和画面变化 ── 判断条件
        └── 执行输入 ── 验证结果 ── 继续或停止
        │
        ▼
桌面后端  X11 → Windows → macOS / Wayland
```

模型负责目标与复杂判断。本地引擎负责确定性步骤，保持桌面连接，按事件或条件推进。遇到意外窗口、定位歧义或超时就停止，返回失败步骤及最后观测。避免盲目重试有副作用的动作。

## M1 · Linux X11 最小闭环

先在当前可用的 Xvfb 环境验证机制。Windows 是后续工业软件落地的优先平台。下面保留 M1 的实现目标，供核对。

1. 在 `src/protocol.rs` 定义动作和结果，用 serde 校验整个请求。拒绝未知字段、过长动作列表、越界坐标和无上限等待。
2. 在 `src/backend/x11.rs` 用 x11rb 复用连接，通过 XTEST 发出点击。以窗口 ID 固定目标，点击前复核窗口身份、可见性和命中位置。使用窗口内相对坐标。
3. 在 `src/runner.rs` 实现顺序执行、单步超时、总截止时间和取消。等待窗口变化时先检查当前状态，再结合事件和有界轮询，防止漏掉变化。失败后跳过所有后续动作。
4. 在 `src/main.rs` 接受标准输入的一份 JSON 请求，标准输出只写结构化结果，诊断写标准错误。先实现 CLI，再将同一执行器包装成 MCP 工具。
5. 在 `tests/` 加入模拟后端测试和 Xvfb 集成测试。准备一个位置固定、点击按钮后关闭的小窗口，测试程序提供确定的按钮中心坐标。可用 xmessage 做初步验证。

### 请求协议

请求上限 64 KiB，1 至 64 个动作，超时为 1 至 60000 毫秒，点击步骤上限 1000 毫秒。拆成多次调用时，后续请求顶层用 `"target":{"id":2097152,"title":"Pilot Demo"}` 传回首次响应的 `window_id` 和对应标题。请替换示例 ID。

```json
{
  "timeout_ms": 3000,
  "actions": [
    {"op":"wait_window","title":"Pilot Demo","timeout_ms":1000},
    {"op":"click","x":240,"y":223,"button":"left"},
    {"op":"wait_closed","timeout_ms":1000}
  ]
}
```

`wait_window` 只允许唯一匹配，并绑定窗口 ID。后续动作沿用该 ID。结果包含 `ok`、`elapsed_ms` 和每步耗时。失败时增加从零开始的 `failed_index`、错误码和必要的状态摘要。默认不保存截图，不记录输入内容。

### 验收

- 一次外部请求完成等待窗口、点击、验证关闭。通过测试程序退出状态或事件记录独立验证点击效果。
- 目标缺失、同名窗口、点击前目标消失、坐标越界、超时和取消均须可测试。用第二个窗口验证失败后没有误点。
- 仅在独立 Xvfb 显示器执行自动化测试。真实桌面接入前补齐显式授权、紧急停止和敏感操作确认。M1 不监听网络端口。
- 用 release 构建预热后各跑至少 30 轮，对比同一场景下逐步调用和一次批处理。固定窗口布局、显示分辨率、机器和动作序列。记录成功次数、失败原因、外部调用次数、端到端耗时 p50/p95，并单列启动开销。
- 用单调时钟分别记录界面变化到输入发出、输入发出到结果可见的耗时。无法直接测量的指标标为未测。纯本地测试只能说明本地开销，模型往返收益需接入真实 Agent 后另测。

## 后续里程碑

| 阶段 | 交付目标 |
| --- | --- |
| M2 | 已用 Codex 客户端和 Python MCP SDK 测试窗口观察与批量点击，已测取消。待测真实模型调用次数与任务耗时。 |
| M3 | Windows 后端优先使用 UI Automation，配合屏幕捕获、区域变化检测和 OCR。在测试环境验证 只读流程。 |
| M4 | 按测量结果引入持续画面采集、本地视觉模型、流程复用和跨平台后端。远程控制另行设计鉴权与权限边界。 |

</details>
