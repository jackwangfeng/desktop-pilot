# 远程画面与跨应用流程

Linux X11 实验依赖 Rust、uv、Xvfb、xauth、xdotool、ffmpeg，以及可通过 SSH 别名 bw 访问的 8103 端口模型 coder390。启动器使用测试用的 Freefall Python 环境。截图及任务说明会传给 BW，只使用隔离测试数据。每次运行在 target 下生成独立目录。

## VNC 纯视觉实验

运行 `scripts/workflow.sh vnc`，需要 x11vnc、TigerVNC Viewer 和系统 Python 的 Tk。服务端和客户端各占一个 Xvfb，通过私有目录内的 Unix socket 连接，禁用 TCP、IPv6 和剪贴板。不要把无密码的测试面板开放到网络。

服务端显示随机六位数。模型只看查看器截图，返回输入框中心、数字和按钮中心。执行器依次点击、键入、点击，每步重新取帧。服务端回执仅供事后验证。复测数字 121988 与回执一致。首测 x11vnc 曾额外监听 TCP6 5900，日志只见本机 Unix 客户端，复测显式设置 -rfbportv6 0 -noipv6 后只出现 Unix 监听。

[标准 RFB](https://www.rfc-editor.org/rfc/rfc6143) 提供像素和键鼠通道。要获得真实控件角色、焦点和启用状态，可在远端另行接入 UI Automation、AT-SPI 或浏览器 DOM。查看器窗口标题和 ID 仅用于绑定本地目标。

对已连接并授权的独立 Xvfb 查看器，可设置 DESKTOP_PILOT_XVFB 与 DISPLAY 为同一个 Xvfb，使用 `target/ff-env/bin/python scripts/remote_viewer.py 窗口数字ID '完整标题'` 启动 stdio MCP。只支持现有执行器允许的按键和文本，不处理登录。RustDesk、跨主机网络延迟、重连和缩放变化尚未验证。

## Python 文档到 Writer

运行 `scripts/workflow.sh docs heapq --interrupt`，需要 Google Chrome、LibreOffice Writer 和 Calc、xprop。浏览器打开 Python 官方文档。模型根据画面、可见控件表与正文片段选择搜索框、选择模块链接并提取源码路径。流程限定站点、GET 表单、模块页和文本格式，按阶段编排。适用于源码在 Lib 下且文件名与模块同名的简单模块。

执行器把数据写入临时 Report.odt。测试让 Calc 在输入前抢焦点，要求收到 focus_lost 后重新观察、聚焦 Writer 并重试一次。保存后校验 ODT 的 content.xml 正文。实测 heapq 通过，正文为 Lib/heapq.py。去掉 --interrupt 可运行正常流程。

## MiniWoB++ 小样本对照

运行 `tests/office/match.sh --miniwob` 或 `MINI_FRESH=1 tests/office/match.sh --miniwob`。使用 [MiniWoB++ 固定版本](https://github.com/Farama-Foundation/miniwob-plusplus/tree/b128d8472480aa7df5152d87d3b4f0d5995eaa7d) 的网页和原生计分，每轮六种任务各两个种子。仅回合结束且 raw reward 为 1 算通过。

| 阶段 | 种子 | DesktopPilot | Freefall Brain |
|---|---|---:|---:|
| 初测 | 137、821 | 8/12 | 4/12 |
| 两端补充可点击文字识别，调整 DesktopPilot 观察逻辑 | 137、821 | 10/12 | 6/12 |
| 丢弃终止标记后的多余指令并重新观察 | 2467、9151 | 10/12 | 5/12 |

两端共享模型、可见控件提取和 X11 执行器。Freefall 使用上游 Brain、LocalDecider 和 SafetyGate，经本项目适配。DesktopPilot 可查询回合结束信号。新种子的 Freefall 有七次提前停止，DesktopPilot 在顺序点击和查找第九条结果时失败，后者重复翻页直到轮次上限。新种子只改变任务实例，题型相同。结果不能外推到全套基准、远程桌面或所有真实网站。
