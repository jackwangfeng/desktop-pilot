# DesktopPilot MCP 演示

## 接入 Codex

预编译包解压后在包目录运行以下命令即可注册。源码目录先执行 `cargo build --release --locked`。注册会修改当地 Codex 配置。本次开发只使用临时配置。

Linux 需要 Xvfb、xvfb-run 和 xauth。压缩包解压后若权限丢失，先执行 `chmod +x scripts/mcp-demo.sh desktop-pilot`。

```bash
codex mcp add pilot -- "$PWD/scripts/mcp-demo.sh"
```

Windows PowerShell 在预编译包根目录使用以下命令。源码构建时可将路径替换为 `.\target\release\desktop-pilot.exe`。

```powershell
codex mcp add pilot -- (Resolve-Path .\desktop-pilot.exe).Path --mcp-demo
```

新开一个 Codex 会话，试试这段指令。

> 使用 pilot 的 observe 看演示窗口，根据图中 Confirm 按钮的位置调用 act。确认返回图里有 Click received，再按新画面点击 Reset，检查是否回到初始状态。不要读取源码或预设坐标。报告每一步的工具耗时。

用 `codex mcp remove pilot` 移除注册。服务没有网络监听，只通过 stdio 传输。若客户端使用远程模型，返回的窗口 PNG 可能被客户端发送给模型。服务本身不保存截图。

## 工作方式

- `observe({})` 返回当前 480 × 280 的 PNG 和带有 `frame_id` 的文本、结构化数据。按钮起始位置从左右两个位置中选取，按下后换边。传 `after_frame` 可等到窗口变化再返回，最长 10 秒。
- `act` 接收最近一次成功返回的编号和 1 至 16 个左键坐标。原点在客户区左上角，坐标与原图像素一一对应。点击前重新核对上一帧，拒绝过期编号。整个列表先做边界校验。每次点击后都等到像素改变，只有最后一帧需要编码和返回。以下是示意值，使用前应读取实际画面。
- `timeout_ms` 默认 3000，范围 1 到 10000，覆盖整组操作。首次启动窗口、客户端传输和模型处理另计。超时或失败后停止后续动作。查看返回的 steps 确认是否已派发输入，再重新 observe。取消通过 `notifications/cancelled`，已经发出的点击不能撤销。同一会话同时只执行一个工具请求。

```json
{"frame_id":123,"clicks":[{"x":119,"y":223}],"stable_ms":0,"timeout_ms":3000}
```

Linux 使用独立 Xvfb 和 XTEST，窗口先画到 Pixmap，再一次复制到界面。Windows 通过同一进程的窗口线程向内存位图重绘客户区，用窗口消息操作按钮。没有读取其他桌面区域。这里只验证自带窗口的像素变化，语义是否正确仍由看图的模型判断。演示默认 `stable_ms=0`，可选 0 至 1000 毫秒的稳定期。带动画的应用可能需要额外等待。默认按需观察，[可开启本地后台采集](realtime.md)，不向模型持续推送视频，未开放任意应用、文本输入或键盘控制。

## 2026-12-21 实测

Codex CLI 0.179.0 的 app-server 使用临时配置调用 MCP。首次 observe 66.39 毫秒，两次 act 分别为 6.81、3.79 毫秒。客户端脚本将 PNG 保存到 target，当前 Codex 会话看图后通过脚本输入坐标，完成 Confirm → Reset → 初始画面。没有另发模型请求，未计入视觉推理耗时。临时客户端的 Responses WebSocket 预连接失败，未影响这三个本地工具请求。

Python MCP SDK 1.30.0 的下表统计预热 3 轮后各 30 轮。每轮执行确认和重置两次点击。使用已知位置，计入 stdio、PNG 编码和 SDK 返回，不含首次观察、测试脚本的图片解码校验和模型决策。单位为毫秒，数值为 p50 / p95。

| 环境 | 稳定期 | 一次批量 | 两次调用 |
| --- | ---: | ---: | ---: |
| Linux Xvfb | 0 | 1.687 / 2.777 | 2.221 / 4.033 |
| Linux Xvfb | 24 | 55.314 / 56.695 | 57.265 / 59.189 |
| Windows x64 / Wine 9 | 0 | 2.584 / 10.386 | 3.068 / 7.755 |
| Windows x64 / Wine 9 | 24 | 61.481 / 64.643 | 63.008 / 66.764 |

240 轮均通过。Wine 下批量的零稳定期 p95 高于逐步结果，尚未验证原生 Windows。固定等待对本场景耗时影响最大。此表不衡量完整 Agent 提速。

## 从源码复测

```bash
cargo test --locked --release
./tests/mcp.sh
./tests/mcp.sh --wine
python3 tests/codex_client.py
```

前两个 MCP 测试脚本用 uv 将 SDK 和 Pillow 安装到 target/sdk。Wine 需 Windows GNU 交叉编译工具链。Linux 测试还检查并发拒绝、取消和恢复。最后一条是交互测试，依次查看终端输出的 PNG 文件，输入两次按钮中心的 x 和 y，以空格分隔。该脚本使用临时 CODEX_HOME，不要求现有 Codex 配置加入 pilot。
