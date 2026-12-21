# DesktopPilot 与 Freefall Brain 的 Office 对照

对照对象是 [walidboulanouar/freefall 0.3.0](https://github.com/walidboulanouar/freefall/tree/67d375713405aab12cea4bc5eadab121d822af71)，固定提交 67d375713405aab12cea4bc5eadab121d822af71。比较的是在共用执行器上的两种决策流程。未测原生客户端的执行速度、语音交互或普通用户桌面。

## 结果

2026-12-21，每题每方一次。单位为秒。失败项的时间仅代表停止或报告完成时刻。

| 输入 | 种子 | 操作方向 | DesktopPilot | Freefall Brain | 文件核验及日志 |
|---|---:|---|---:|---:|---|
| 简要 | 87 | Calc → Writer | 2.229 ✓ | 0.901 ✗ | Freefall 读对 463 后直接报告完成，未写入 |
| 简要 | 19 | Writer → Calc | 4.696 ✓ | 7.127 ✗ | 适配器未实现 move，后来安全检查因焦点未知拦下回车 |
| 分步 | 42 | Calc → Writer | 2.210 ✓ | 1.686 ✓ | 两者均保存 224 |
| 分步 | 53 | Writer → Calc | 5.160 ✓ | 2.887 ✗ | Freefall 切到 Writer 后报告已保存 PO1602，未返回 Calc 写入 |
| 分步 | 95 | Calc → Writer | 2.350 ✓ | 3.146 ✓ | 两者均保存 133 |
| 分步 | 27 | Writer → Calc | 4.889 ✓ | 2.909 ✗ | Freefall 切到 Writer 后报告已保存 PO5143，未返回 Calc 写入 |

DesktopPilot 通过 6/6，Freefall Brain 通过 2/6。每次源文件都未改变。两组共同成功的任务速度各胜一次，样本不足以评定速度排名。只涉及两类固定布局，DesktopPilot 有专门的 Office 提示和组合动作，结论限于此测试。

Freefall 在 42 和 95 上均用一次模型请求连续输出多步。种子 42 的保存快捷键在 1.686 秒返回。种子 95 的保存快捷键在 1.644 秒返回，直至 3.146 秒才结束，间隔与 Freefall 默认的 1.5 秒界面反馈等待一致。适配器只在操作后推送新帧，可能影响等待。不能把这个差值解释成模型推理时间。DesktopPilot 这两题各调用模型四次。

附加复测只针对简要任务 19。在 Xvfb 中支持 move 后，Freefall 两次移动均成功，但前 13 轮未产出有效操作，最终触及 18 轮上限，耗时 9.608 秒。未替换正式结果。

## 方法与限制

- 在 Linux 上构建上游 Rust 客户端，实测命令行拒绝 Drive，因为没有应用内同意流程。Background 绑定单个应用。参见[上游说明](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/clients/README.md)。采用上游 Python Brain、FrameRing、LocalDecider、SafetyGate 和 vLLM 流式 provider。未改动上游源码。适配器通过 CommandSink 提交有限的输入到隔离环境，禁用真实用户桌面，无人审批的确认请求不会自动通过。
- 相同机器、相同 BW GPU 3 模型 coder390，温度 0、关闭思考。两边通过 SSH 调用，Freefall 用回环端口转发，DesktopPilot 用 stdio。独立 Xvfb 1024×768，分别生成新文档。成对输入的任务文本和初始画面相同。简要组也提示用 Alt+Tab 切换及 Ctrl+S 保存，分步组补充选择和输入步骤。每方各有三次先运行。
- DesktopPilot 用 PNG、窗口元数据、受限 JSON、focus、replace、fill 等专用动作。Freefall 使用 JPEG 95、上游通用 Linux 提示和流式命令。适配器支持 Alt+Tab 切换两个窗口、左键单击、纯文本和有限快捷键。没有原生辅助功能树和独立视频推送，单个按键会等待 MCP 返回。Freefall 的本地完成检查在测试中返回 0.50，报告 done 不保证文件正确。
- 运行计时含初次观察、模型往返、命令执行和规划器自身的等待。排除 Office 启动、录屏后处理、统一的 400 ms 落盘缓冲和文件复核。各方最多 18 轮、75 秒。外部评分读取 ODT 正文或 ODS 全表非空单元格，核验源文件字节未变。未通过的任务不参与耗时胜负比较。

## 重现

按 [Office 环境说明](office.md) 配置 Linux、Rust、uv、FFmpeg 和 SSH 别名 bw，确认 BW 回环 8103 提供 coder390。运行以下命令会在 target 下安装独立环境、拉取指定上游版本并录制测试桌面。

```bash
tests/office/match.sh
tests/office/match.sh --retry-move
```

正式结果保存在打印的 target/match.* 目录中。每个子目录含 result.json、截图、测试文件和 Office.mp4。可用下列命令复核单独保存的原始结果。

```bash
target/ff-env/bin/python tests/office/score_match.py target/match.具体目录
```

发布包的 evidence 目录保留逐次文件、录像、日志和 results.csv。retry-move 为额外测试。
