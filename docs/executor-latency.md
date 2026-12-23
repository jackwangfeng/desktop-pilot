# DesktopPilot 执行层耗时复测

2026-12-23 · 开发预览 · [48 轮记录](executor-latency.jsonl)

本次固定动作，不加载模型。两条路径分别测量，均以应用回执为准。每个条件各六轮，交替新旧顺序，表中均为中位数。小样本不估算长尾。

| 路径 | 旧版 ms | 新版 ms | 降幅 |
|---|---:|---:|---:|
| Mac 直连，四个方向键 | 2287.5 | 187.5 | 91.8% |
| Linux 表单，应用立即确认 | 201.5 | 115 | 42.9% |
| Linux 表单，应用延迟 40 ms | 364.5 | 224 | 38.5% |
| Linux 表单，应用延迟 160 ms | 431.5 | 362.5 | 16.0% |

## 直连画面

167 上运行 1920×1080 的 DesktopPilot 共享和独立 AppKit 离线窗口。两组均输入右、下、左、上，检查画面标志与应用计数。旧脚本对每个按键分别取帧、派发、等待 180 ms 后复核，末尾另等 900 ms，固定等待合计 1620 ms。新脚本检查写入响应携带的画面，未到达预期状态才继续拉取。验证后最后两键合为一批，应用按顺序处理四键才返回回执。画面读取由 13 次降至 5 至 6 次。12 轮均收到预期序号。服务器中断前另有 11 条探索记录，未纳入本次完整复测。

这是 Python 直连实验适配器的测量。未计入 TLS 登录、窗口启动、模型、真实微信、剪贴板验证或消息网络投递。四键的状态标识不能直接当作其他应用的提交依据。真实应用须另接目标检查、精确正文读回和独立成功回执。传输或验证失败时不得重放写入。

复现时仅在专用空闲 Mac 测试桌面运行，会临时聚焦测试窗口并输入方向键。通过已信任的 SSH 连接编译测试窗口，确认共享端口与证书指纹后使用以下命令。密码由标准输入提供，勿写入命令或日志。

```bash
scp scripts/vision/LoopFixture.swift "$MAC_USER@$MAC_IP:DesktopPilotLoop.swift"
ssh "$MAC_USER@$MAC_IP" 'swiftc DesktopPilotLoop.swift -o ~/.desktop-pilot/loop-fixture'
read -rs PASSWORD
printf '%s\n' "$PASSWORD" | python3 scripts/vision/bench_loop.py "$MAC_IP" "$PIN" --user "$MAC_USER"
unset PASSWORD
python3 scripts/vision/test_action_loop.py
```

## Rust 调度器

Linux Xvfb、GTK、AT-SPI 和本机套接字。带图回放填写随机票号并提交，独立检查票号和唯一提交记录。36 轮均通过。Rust 的计时涵盖观察、回放决策、执行和回执检查。控件回执只请求控件信息，像素回执仍需图像。原先每次未确认后固定睡眠 80 ms，现在从 4 ms 起逐步退避到 80 ms，扣除观察本身的时间。观察不稳定时仅重试读取。保留三秒回执期限和禁止重复提交的限制。结果随应用响应和系统负载波动。

复现前保存原版本 pilot-agent 和配套 pilot-cli 到同一个独立目录，再运行以下命令。脚本会编译工作区新版并交替测试。

```sh
scripts/test-agent.sh --compare /absolute/path/to/old/pilot-agent
```
