# macOS 上的搜索任务对照

2026-12-23。在同一台 Mac 上启动 Freefall 自带的 SwiftUI FixtureApp。每次都开新进程，六个关键词依次为 Cedar、Maple、Birch、Aspen、Olive、Hazel，每组交替先跑哪一方。每次要求填入一个关键词并按一次 Search。测试在应用外通过 Freefall 的只读 AX 命令检查 `result-label`，只有程序报告完成且标签恰好为 `Results for <关键词>` 才通过。标签不能证明搜索次数，因此还检查日志里是否只有一次提交命令。六次是同一流程的重复测量，不能代表其他应用。

## 计时和配置

- Freefall 67d3757 的 Swift 客户端通过 Drive 连接 Brain，采集范围限定 FixtureApp，允许画面和控件。Brain 在 Linux 上，模型为 BW coder390，`FREEFALL_REASONING_EFFORT=none`。计时从客户端记录 `input.text.append` 到 `task … done`，不计连接准备和任务结束后的空闲时间。日志精度为 10 毫秒。
- DesktopPilot 0.18.0-dev 使用本机窗口、Rust pilot-agent 和 macOS 原生执行器。给相同模型的输入是控件列表，任务另外声明允许填写和点击 Search，并指定预期结果。以 Fixture 标签为锚点，成功后单独保存一份技能，再在新窗口回放同一个词。计时从启动 pilot-agent 到进程退出，包含 CLI 启动、观察、派发和回执校验。回放不调用模型。
- 都排除测试应用启动和额外的外部读回。两套计时和上下文不同，比较的是当前工作流。CSV 中的 action_ack_ms 记录 Freefall 从目标到按键命令成功的日志时间，DesktopPilot 为到 invoke 成功为止各步观察、模型和派发耗时之和，后者不含进程启动等开销。两者都不是屏幕实际亮起时间。

## 失败记录

预跑遇到同名控件冲突和写入 AXValue 后 SwiftUI 未更新。先按动作和名称共同定位，并对空白输入框聚焦后使用可用的 AXSelectedText 写入。下表记录完整批次，保留了失败结果。

| 批次 | DesktopPilot | Freefall Drive |
|---|---|---|
| before，修复同名和输入后 | 0/6 | 6/6 |
| focus，尝试释放输入焦点 | 0/6 | 6/6 |
| refreshtrial，额外重读控件 | 0/6 | 6/6 |
| offline_data，不用模型，预设两步 | 0/6 | 未跑 |

这些失败均发生在点击前，原生执行器返回 `stale_image`，结果标签仍为 No search yet。独立采集输入后的 14 帧，输入框边框动画约在 0.5 秒内结束，之后差异集中在 3×16 像素的插入光标。撤销额外重读。最终实验在临时聚焦空字段后选中刚写入的内容，下一次抓图等到距写入至少 420 毫秒。保留原有整帧校验。选区会影响后续手工输入，等待时间也会增加延迟，其他控件和系统动画设置仍需验证。

## 修复后

[逐次结果](freefall-mac-drive.csv)包含 60 次运行，最终一批为 final。表中两列时间分别取中位数。

| 方式 | 终态正确 | 到点击确认 | 到任务完成 |
|---|---:|---:|---:|
| Freefall Drive | 6/6 | 595 ms | 1,565 ms |
| DesktopPilot 模型执行并学习 | 6/6 | 约 2,191 ms | 2,304 ms |
| DesktopPilot 同词技能回放 | 6/6 | 约 1,182 ms | 1,287 ms |

最终 18 次均只记录一次写入和一次提交。第一组 DesktopPilot 模型执行耗时 3,109 毫秒，已计入样本。Drive 先点击，之后等待完成确认。DesktopPilot 回放省掉了两次模型调用，完成耗时比 Drive 降低约 18%，但仍更晚点击。没有测 Freefall 的预设脚本，也没有测跨任务泛化。下一步可在保留画面校验的前提下缩短焦点动画等待，并测量单次规划连续动作的效果。
