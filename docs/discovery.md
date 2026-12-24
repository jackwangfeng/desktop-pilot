# 根据窗口变化执行任务

2026-12-23，DesktopPilot 开发版与 Freefall 67d3757。使用 BW coder390，Freefall 使用本地决策器。[接口示例](pilot-agent.md#根据当前窗口选择动作)

## Mac 原生表单

167 上运行独立的 AppKit 测试应用。每批含两个单字段、两个双字段和两个多阶段任务。每题各跑一次，轮换先后顺序。双方收到相同目标，目标含首个按钮名。DesktopPilot 还收到本批通用的授权集合、Workspace 锚点和 Completed 验收条件，通过辅助功能获取控件。Freefall 使用 Mac Drive Test 的应用捕获模式。两边输入信息和执行路径有差异。

测试作者知道模板。每批在确定代码后抽取输入和字段排列。执行器拿不到评分器预存的后续按钮顺序。应用独立记录每次按键时的字段值，要求所有值、按钮次数和顺序完全匹配。reported 表示工具自报，verified 表示应用记录通过。

第一批有一道题在 Review 后再次提议写入，执行器拒绝。随后把翻页提示限定为仅选新出现的按钮，第二批改用另一套字段和流程。两批版本不同，旧题复测和技能回放单列。这里没有第三方盲测。

app_ms 从准备好的任务发送到最后一次正确按钮回调，Drive 起点通过轮询 input.text.append 日志近似。只统计成功任务。DesktopPilot 的 setup_ms 单列，包含 prepare，未包含查找窗口。Drive 未测同口径准备时间。计时不含最终验收和退出，不代表冷启动或用户等待时间。

| 轮次 | DesktopPilot | Freefall Drive |
|---|---:|---:|
| [第一批](holdout-mac-1.json) | 5/6 | 4/6 |
| [第二批](holdout-mac-2.json) | 6/6 | 4/6 |

[逐题明细](holdout-mac.csv)显示双方均完成的八道题，准备完成后到应用回调的中位数分别为 569 和 701 毫秒。DesktopPilot 加上 prepare 后为 975 毫秒。四道多阶段任务中，Drive 均报告完成，实际少按一到两个按钮。

第二批完成后反转权限顺序，更换窗口内字段位置和输入值。[六次回放](holdout-mac-replay.json)全部通过，模型请求为零，应用回调中位数 196 毫秒，计入 prepare 为 530 毫秒。没有同条件的 Freefall 学习回放数据。

## Chrome 真实网页

使用现有网页执行路径，和 Mac 新功能分开计分。页面加载后阻断网络。dp 和 ff 共用输入工具，drive 使用 Linux 原生客户端库。包搜索、百科搜索和两个单位换算两边均通过。四题网页状态稳定时间中位数分别为 440 和 736 毫秒，程序返回时间中位数分别为 1988 和 1086 毫秒。贷款表单均未通过。Drive 前四题被隔离环境的确认策略拦住，不能据此排名。

BMI 首轮就绪检查错误地要求隐藏的单选控件有可见宽度。改查可见标签后仅重跑该题，三条路径的 Chrome 校验上下文都丢失，排除该题。保留[原始记录](holdout-web-original.csv)、[重测后明细](holdout-web.csv)和[题目](holdout-web.json)。verified 为 0 也包括未能验证的任务。

## 复核

第二批完成后，第一批旧题复测仍未通过。后续请求改为只带目标、已按按钮和新候选，删除重复的字段历史。[中间版本](holdout-mac-intermediate.csv)通过 11/12，旧题恢复，另一题却在 Prepare 后停止。对同一输入单独请求模型复现了 null。最终提示说明用户已经要求继续时，无需逐个点名后续步骤，仍允许模型拒绝不明确的操作。

在记录包根目录执行以下命令可以从应用回调、控件位置和任务清单复核通过率。耗时取自运行时进度记录。mac 与 mac2 为两批对照，mac3 与 mac4 是后续只跑 DesktopPilot 的回归。

```sh
python3 tests/flows/score_mac_blind.py records/mac records/mac2
python3 tests/flows/score_mac_blind.py records/mac3
python3 tests/flows/score_mac_blind.py records/mac4
```

[最终版本](holdout-mac-regression.csv)在这 12 道已知题上通过 12/12。四个多阶段流程均有三次正确回调。由于看过旧题并修改过提示，不能替换最初的对照成绩。
