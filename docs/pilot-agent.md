# pilot-agent 开发预览

`pilot-agent` 把任务、模型和执行授权分开。每个任务只启动一个同目录的 `pilot-cli` 进程，不启动远程共享。现有的 CLI、MCP 和 Flutter 查看器可独立使用。当前验证的是单个目标上的有限动作，尚不支持通用多应用规划。

## 运行

```sh
cargo build --locked --release -p pilot-web -p pilot-agent --bin pilot-agent --bin pilot-cli
target/release/pilot-agent --capabilities
cargo test --locked -p pilot-agent
```

`--capabilities` 列出当前平台实现的上限。每次派发还要检查任务允许的范围、启动参数、实际控件能力与宿主权限。报告中 `writable` 只表示调用方请求了写入。请勿将未经检查的任务文件直接交给可写会话。

```sh
pilot-agent TASK.json MODEL.json [--write] [--images] --window XID
pilot-agent TASK.json MODEL.json --write --images --desktop [KEY]
pilot-agent TASK.json MODEL.json [--write] [--images] --invite-stdin
pilot-agent TASK.json MODEL.json [--write] [--images] --socket /absolute/path/to/live.sock
```

前两种目标在 Windows 和 macOS 可用。Unix 套接字使用本地绝对路径。单窗口邀请从标准输入首行读取，不能放到模型配置和命令行中。Mac 同时保留配套 `libpilot_host.dylib`，按[本机权限说明](ai-client.md#本机执行器)配置。整桌面模式的 `KEY` 来自 `pilot-cli --local list_displays`。窗口会话不会自动升级为整桌面权限。

## 任务与模型配置

窗口任务示例见 [ticket.json](../pilot-agent/examples/ticket.json)。任务文件由操作人编写，`allow` 精确列出可操作的控件名。控件必须可用且唯一，输入内容还必须来自目标文本或标签原文。回执用 `"expect":{"name":"Verified","role":"label"}`，可省略角色，重名时停止。整屏任务用 `"allow":{"click_rect":[左,上,宽,高]}` 和 `"expect":{"x":10,"y":20,"rgb":[0,255,0]}`，矩形按原截图整数像素定位，左上包含、右下不含。像素变化只能证明画面结果。已经满足预期时不派发输入。

- 离线模型配置示例为 `{"provider":"replay","actions":[{"op":"set_text","name":"Ticket number","value":"123456"},{"op":"invoke","name":"Verify"}]}`。示例编号要与测试标签对应。回放只用于执行器回归。
- [BW 配置](../pilot-agent/examples/bw.json)用 `curl` 请求本机回环的兼容接口，要求服务接受 JSON 输出、禁用思考选项和多模态消息。先自行建立可信的本地端口转发。仅本地地址不保证数据留在本机，转发目的地要由部署者确认。
- [流式配置](../pilot-agent/examples/stream.json)由外部调用方提供音视频时钟。每轮标准输出一行 `type=observation` 的 JSON，包含目标、允许列表、历史、当前控件和观察序号。使用 `--images` 时还包含 `png_base64`。在 12 秒内从标准输入返回一行 `{"turn":1,"action":{"op":"listen"}}` 继续观察，或用本轮序号和完整的动作建议。最终输出一行结果。流中有敏感内容，不要直接记录标准输出。音频由外部适配器传给模型，Rust 不采集麦克风。

默认只读，若尚未满足回执条件就返回 `read_only`。不开 `--images` 时只提供控件信息，控件名称也可能敏感。整屏任务必须启用图像。观察序号与原生帧凭据分离，模型不能提供原生 ID、命令行或邀请。每个填写目标最多写一次，调用按钮或点击后只轮询回执。连续不稳定只重试观察，写入失败不自动重放。超时或回执不明需人工复核。Ctrl+C 标记取消，返回调度器后丢弃旧建议，无法撤回已派发操作。当前没有高风险动作的逐次确认界面，仅在受控测试任务中使用。

## 复测

Linux 需要 Xvfb、D-Bus、xdotool、Python GTK/AT-SPI、Pillow 和项目已有的 live 依赖。使用隔离测试窗口，随机票号和独立提交日志。下列三种运行方式分别覆盖离线回放、BW 控件与附图推理、额外的真实 TLS 邀请。指定私网 IP 时会创建仅测试期间有效的测试窗口共享。

```sh
scripts/test-agent.sh
# 另一个终端运行 ssh -N -L 127.0.0.1:38103:127.0.0.1:8103 bw
scripts/test-agent.sh --bw
scripts/test-agent.sh --bw --tls PRIVATE_IPV4
```

2026-12-23，Linux 同机 Unix 套接字与同机 TLS 各完成回放、BW 控件及 BW 附图测试，六次均获正确票号且只提交一次。另由 Mac 客户端通过局域网连接 Linux 测试窗口，两种 BW 模式均取得唯一回执。Mac 本机桌面权限独立于此项测试。Windows 本机模拟表单和随机画布跑通过，但复测中曾出现重复回执、未收到回执及窗口不稳定，尚未通过发布验收。流式模型验证另见[音视频实验](omni-control.md)。

执行器对照数据与复现步骤见[执行层耗时复测](executor-latency.md)。
