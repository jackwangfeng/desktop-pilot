# Freefall Drive 客户端实测

2026-12-23，沿用 [上一轮的 8 个网页任务](freefall-2026-12-23.md) 和相同判分条件。[逐项操作和终态记录](freefall-drive-2026-12-23.csv)

## 实际运行的版本

- 固定 Freefall 67d3757。原版 Linux 无界面命令行拒绝 Drive。上游 Xvfb 端到端自测通过，其中 Drive 部分测试了 XTest 发送 Esc 和事件标记。完整网页测试另用 [隔离测试入口](../tests/web/drive/xvfb.rs)，直接链接未修改的 freefall-linux 和 freefall-client-core。入口要求显式同意在一次性 Xvfb 上运行并向 BW 发图，校验显示服务、回环连接和会话归属，保留输入接管，拒绝需单独确认的操作。
- 运行真实 Freefall Brain、Drive 协议、Linux X11 截图和 XTest 键鼠。只发送测试桌面，未注入网页控件表，未调用 DesktopPilot 输入后端。按上游 Rust 轮询方式每秒请求一次新帧。使用 Chrome 144、独立配置，交互前断网。时间从任务开始计至保持正确的最后一次状态转换，排除浏览器加载及会话握手。
- macOS 167 的 Swift freefall-client 增加了权限设置入口，保留上游 Drive 执行路径。系统授权后，限定采集 FixtureApp 窗口。BW coder390 通过 ax-insert 填入 Cedar，再通过 ax-press 按下 Search。从提交任务到按钮执行约 710 毫秒，到报告完成约 1630 毫秒。另起进程读取结果为 Results for Cedar。这次仅验证原生控件操作，未计入 Linux 网页成绩。
- 预试用默认推理设置跑了 Python 文档和 Wikipedia，分别 2001 和 1601 毫秒达标。正式批次用同一 BW coder390 27B，设置 FREEFALL_REASONING_EFFORT=none，保留上游温度 0.2。旧批次使用温度 0 并关闭思考。没有控制模型服务负载与初始页面像素，不作同条件速度排名。

## 观察

Drive 报告 8 次完成，网页终态通过 4/8。Wikipedia 744 毫秒、温度预设 679 毫秒、Python 搜索框 1610 毫秒、深色主题 671 毫秒。计算器、日期表单、长度换算和地图未通过。长度换算在 936 毫秒已正确，后续又点击两次，在 1314 毫秒失去正确状态。

仅这 4 项共同成功样本的达标时间中位数，Drive 711.5 毫秒，上轮 Freefall Brain 加共用执行器 814 毫秒，上轮 DesktopPilot 通用模式 514 毫秒。Drive 在两项上快于旧 Freefall 组合。上轮两种通用模式均通过这 8 项。比较受可见控件、截图与推理参数差异影响。

21 条点击或输入指令的 Brain dispatch 中位数 6.1 毫秒，表示从模型产出完整指令到大脑派发的时间，不含模型生成、客户端实际执行和页面反馈。

## 复跑

确认允许将隔离的公开网页截图发给 BW 后执行以下命令。依赖同上轮，另需本机 Rust 工具链。

```sh
tests/office/match.sh --prepare
tests/web/drive/match.sh --consent-xvfb-bw
```

在输出目录中查看各任务的 result.json、客户端日志、runs 下的 Brain 时序和 results.csv。
