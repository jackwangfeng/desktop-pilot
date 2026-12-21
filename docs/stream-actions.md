# 流式 Office 操作

在 Linux 独立 Xvfb 测试桌面上，DesktopPilot 逐行接收命令。第一行通过检查即可执行，其余行在模型生成时排队。模型看到的是测试文档和任务，预期答案和文件校验器留在本地。

## 使用

先配置 [Office 环境](office.md) 和 SSH 别名 bw，使用 GPU 3 的 coder390。预编译包自带 Linux 引擎。要使用 GPU 0，需要按 [JoyAI 说明](joy-direct.md) 更新 BW 的 worker.py 和 start.sh，并在新版 joyact 服务上运行。使用旧服务时请先等旧会话结束。

```bash
RECORD=1 scripts/office.sh --stream-actions --seed 42
RECORD=1 scripts/office.sh --stream-actions --seed 19 --reverse
scripts/office.sh --stream-actions --seed 87 --interrupt
RECORD=1 scripts/office.sh --joy-stream --seed 19 --reverse
```

- 27B 通过 SSH 和回环 vLLM 的 SSE 接口返回命令行。只有完整的行可以入队。JoyAI 从同一个视觉 KV 会话增量解码命令。生成期间客户端仍然采集画面，模型完成一批输出后才能继续读入新的背景帧。
- 支持两种流程。Calc 到 Writer 读取指定数量、切窗、替换、保存。Writer 到 Calc 先请求切到来源窗口，拿到新图后再请求切回、选格、填写和保存。命令顺序由应用模板限定，模型负责读取内容和目标地址。工具不读取标准答案。这一版适合明确的跨文档转录，未测试任意应用或任意指令。
- 每个动作都绑定更新后的窗口和 frame_id。Rust 仍检查焦点、窗口身份、全帧变化和写权限。快速模式每隔约 8 ms 采样，至少观察 48 ms 并等待约 32 ms 稳定。对 fill 和 replace 另检查文档区域变化。1024×768 测试布局使用 y=120 到 699，阈值 12 个像素。680 ms 时未观察到编辑变化就停止。像素变化只证明有重绘，内容正确性另由测试脚本读取保存的文件确认。
- 派发前发现失焦或过期会丢弃剩余命令，重新观察，最多五个请求。已成功写入后不会重复输入。如果在写入后失焦则中止。传输断开不会撤销已经执行的操作。时间记录在 result.json 的 requests 和 steps 中，单位毫秒，均相对 Agent 启动。
- 兼容单步模式。仅启用快速等待可传 --fast-office。所有实操仅在临时测试副本中进行。

## 对照方法

```bash
tests/office/match.sh --stream-actions
tests/office/match.sh --repeat-save
PYTHONPATH=scripts:src target/sdk/bin/python tests/office/test_stream.py
```

沿用[初版对照](freefall-match.md)的上游版本、模型、应用、模板数据和磁盘验收条件。双方都使用快速等待。Freefall 端支持在隔离桌面移动指针。Linux 命令行的 Drive 模式不开放，采用原版 Freefall Brain 和安全检查，接到共同的 DesktopPilot MCP 执行器，未提供原生辅助功能树。Freefall 用通用指令与 JPEG，DesktopPilot 用 Office 专用组合动作、受限输出与 PNG。双方并非功能完全等同，不能外推到原生客户端或通用桌面性能。

主测试交替安排先后顺序，每题每方一次。计时包含首次观察至 Agent 返回，排除 Office 启动、模型预热和末尾的 400 ms 文件检查缓冲。单独复测双方均成功的两题，每题再跑两对，交换顺序。复测从共同的任务入口开始，每约 10 ms 检查文件修改时间和实际正文，记录首次读到正确新文件的时间。最后再次校验目标及源文件。结果详见下表。

## 实测记录

| 任务 | DesktopPilot | Freefall Brain |
|---|---:|---:|
| 简要 87，写 Writer | 1.111 秒 | 未修改文件，提前报告完成 |
| 简要 19，写 Calc | 1.198 秒 | 向用户询问订单号，未完成 |
| 分步 42，写 Writer | 0.738 秒 | 1.611 秒 |
| 分步 53，写 Calc | 1.224 秒 | 输入前画面过期，执行器拒绝 |
| 分步 95，写 Writer | 0.740 秒 | 1.561 秒 |
| 分步 27，写 Calc | 1.251 秒 | 从 Writer 读到订单号后直接报告完成，未写入 |

六题通过 6/6 和 2/6。只有两题双方都通过，可以直接比较耗时。以分步 42 为例，DesktopPilot 在 504 ms 时开始切窗，658 ms 收齐计划，738 ms 保存按键返回。Freefall 同样一次请求产生多条指令，1365 ms 保存按键返回，1611 ms 报告完成。结果包含提示、动作粒度、推理传输和界面等待等差异，无法单独归因于流式传输。

| 复测顺序 | DesktopPilot 正确落盘 | Freefall 正确落盘 |
|---|---:|---:|
| 42，Freefall 先 | 743 ms | 1424 ms |
| 95，Freefall 先 | 742 ms | 1388 ms |
| 42，DesktopPilot 先 | 753 ms | 1431 ms |
| 95，DesktopPilot 先 | 753 ms | 1384 ms |
| 中位数 | 748 ms | 1406 ms |

复测 8 次均成功。这两道题方向相同，均从 Calc 读数并写入 Writer。相比 Freefall，首次正确落盘的中位耗时降低 46.8%。两边均只请求了一次模型。复测后进一步收紧断流处理，将保存指令保留到收到流结束标记。未发现测试期间有断流。

另测 GPU 0 的 JoyAI，未调用 27B。初版反向任务在切窗前输出 stop。明确先取来源窗口后，种子 19 和 53 的反向测试分别用时 1.146 秒、1.091 秒，种子 42 写 Writer 0.785 秒。以上不纳入同模型对照。
