# 两个同名的 Freefall 项目

2026-12-20 查阅公开文档和源码。后续已编译多模型版的 Linux 客户端，并运行 Python Brain。见[实测报告与限制](freefall-match.md)。

## 多模型 macOS 助手

[walidboulanouar/freefall](https://github.com/walidboulanouar/freefall/tree/67d375713405aab12cea4bc5eadab121d822af71) 用语音和屏幕信息驱动模型。README 介绍了本地快捷命令、模型规划、权限确认、MCP 和分段计时。它的 [Python 执行器](https://github.com/walidboulanouar/freefall/blob/67d375713405aab12cea4bc5eadab121d822af71/src/freefall/act/executor.py) 区分预演与实际输入，保留紧急停止和释放按键的入口。

DesktopPilot 已加入 `--dry-run`，通过正常请求验证后打印计划，在解析阶段结束。它适合先核对批量操作的顺序、目标和坐标。它无法验证现场是否有遮挡。后续 MCP 客户端可复用同一套验证与执行逻辑，分开报告客户端往返、模型耗时和本地执行时间。

## 跨平台 Skydive 客户端

[colonelpanic8/freefall](https://github.com/colonelpanic8/freefall/tree/307976d87f968b4bf3e6aa1940c431041d6465f7) 是面向 Linux、Windows 和 Android 的非官方客户端。在线能力依赖 Skydive。它的 [Rust 沙箱](https://github.com/colonelpanic8/freefall/blob/307976d87f968b4bf3e6aa1940c431041d6465f7/src/sandbox.rs) 绘制合成桌面，用按钮命中测试决定是否推进。这里对我们最有用的是把“输入已提交”和“应用确实响应”分开验证。

DesktopPilot 的 demo 用独立进程创建实际窗口。按下和释放都在按钮内才算成功。测试还在同一位置放置遮挡窗口，检查执行器是否拒绝误点。下一步可在两个后端共用的测试窗口中加入第二个随机位置的按钮，以检验观察和再次定位能力。
