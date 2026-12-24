# Freefall Drive 怎样缩短两次动作之间的等待

阅读版本为 Freefall 67d3757。平台是 macOS，目标是原生 FixtureApp。参见[六次搜索记录](freefall-mac-drive.md)。Freefall 的客户端进程已经连接，DesktopPilot 从启动进程开始测。下列动作间隔使用同一客户端内的时间戳。

## 从模型到按钮

1. [Python 决策循环](https://github.com/walidboulanouar/freefall/blob/67d3757/src/freefall/brain/loop.py#L1819-L1953)一边接收模型输出，一边按行解析。完整指令可单独开始评估。一个队列按序派发，另起任务观察应用响应。流出现不一致时停止本轮。一次输出可以含填写和点击两行。
2. [Swift 客户端](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallClient/ClientSession.swift#L701-L761)发送图像后异步更新控件表。正在读取时只保留最新待处理帧。客户端保留控件引用，模型使用表号和元素序号。[执行入口](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallClient/ClientSession.swift#L1291-L1314)遇到过期表会拒绝动作。
3. [执行器](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallClient/Executor.swift#L900-L989)对元素命令重新读取目标。[身份检查](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallCore/ElementTable.swift#L31-L48)比较进程、角色、名称和位置尺寸，几何误差允许 1 个逻辑点。按钮支持 AXPress 时直接调用。普通文本先尝试 AXSelectedText 并读回。此次日志确认使用 ax-insert 和 ax-press。
4. 六轮中从填入成功到点击成功分别约 40、40、30、20、30、20 毫秒，中位数 30 毫秒。日志粒度 10 毫秒。这包含指令调度，不能当成单个系统 API 的耗时。首次用户指令到点击中位数为 595 毫秒。

## DesktopPilot 对照

默认流程一次模型请求决定一个动作。纯控件任务也会在观察和派发时抓图，且临时聚焦空字段后等待边框稳定。实验只在单独构建的 Mac 测试库中使用无图路径，沿用 Rust 的一次性帧标识、权限和完整控件树比对以及 Swift 的控件重查。移除对输入内容的自动选中和 420 毫秒等待。模型和允许操作范围不变。外部读取结果标签，并检查两次动作的确认记录。

无图实验无法检测仅画面改变的提示、遮挡或未进入控件树的文本变化。不能用它自动替换默认校验。借鉴流式派发时仍需让第二个动作依赖第一个动作的成功确认，重新检查窗口和目标，并在用户接管、控件变化或结果不明时取消剩余动作。

## 输入监控和接管

[输入监听](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallClient/InputTap.swift)通过只读事件监听取得事件，过滤带有自身标记的注入输入。[接管规则](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallCore/Safety.swift#L95-L167)区分按键、点击、拖动、滚动和连续移动。标准设置下 250 毫秒内的三次鼠标移动可触发接管。Drive 默认允许真人输入打断，Background 默认不会因普通输入打断，双击 Esc 可以停止。未带自身标记的输入也可能来自其他软件，不能据此确定输入者身份。

[会话管理](https://github.com/walidboulanouar/freefall/blob/67d3757/app/Sources/FreefallClient/ClientSession.swift#L1348-L1389)在打断时丢弃待执行动作、更换会话内的执行代号、释放按住的输入，并把中断通知 Brain。已经生效的点击无法撤回。Drive 建立连接之前必须成功启动监听。

DesktopPilot 的 macOS 共享端在允许控制时注册 Control + Option + Esc 停止快捷键，见 [Host.swift](../macos/Host.swift)。[本机 AI 调度器](../pilot-agent/src/main.rs)支持 Ctrl+C 请求取消。两者均不能实现上述自动接管。后续应分开处理本机 AI、后台指定窗口与普通远程共享。前台 AI 被打断时清空待执行动作，阻止旧模型响应迟到后继续执行，保留共享连接。只需要判定接管的事件类别和时序，不记录输入文本。

## 167 实验结果

[42 次记录](freefall-ax-trials.csv)。paired 批次的 base 和 stdplay 是带像素校验的对照。paired 的 dp、stable 和 yielded 分别尝试读取一次、连续读取两次、间隔 15 毫秒读取两次，三组模型执行均为 0/6，因控件变化停止。单独探测时首次观察有 17 个控件，之后出现第 18 个。warm 在第一次读取时给窗口 140 毫秒完成加载并核对两次结果，后续两次读取之间不再定时等待。这个常数仅供实验。

| 路径 | 通过 | 完成中位数 | 模型中位数 |
|---|---:|---:|---:|
| 默认模型执行 | 6/6 | 2333 ms | 891.5 ms |
| 实验模型执行 | 6/6 | 1525.5 ms | 879.5 ms |
| 默认技能回放 | 6/6 | 1291 ms | 0 ms |
| 实验技能回放 | 6/6 | 572.5 ms | 0 ms |

最终版与对照分批运行，所有任务是同一测试窗口的六个搜索词，技能回放复用同词。实验版的模型耗时相近，节约主要来自减少观察和派发等待。未改动生产应用，也未加入输入监听。
