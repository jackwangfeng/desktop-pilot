# DesktopPilot 0.21.0

2026 年 12 月 26 日 · 构建 106 · [下载客户端及 Skill](https://desktop.zzss.fun/#download)

## 让 Agent 在页面变化后继续工作

- 控制端在授权的整桌面会话中提供控件分组、页面变化提示和原分辨率局部截图。Windows UIA 增强复合按钮、输入框和可见文本读取，macOS AX 增加关联标签和命中检查。
- 外层 Agent 可以用 CLI 或 MCP 一次提交最多 8 个已知控件的动作。需要跟踪动态页面时，可订阅画面、控件与事件，或用队列逐步追加动作。
- 失败回执说明哪些动作已经发出、目标为何不可用，以及下一步应检查的视图。结果未知时先核查现场，避免重复提交。
- 网页只返回部分控件时，检查 `controls_more` 并连续翻页。局部截图和普通观察会重新从第一批开始。只用最新视图的控件 ID。
- 画面变化或高亮仅用于定位。核实价格、数量等具体内容需要读出实际值。敏感操作前请保留人工确认。

[整桌面示例](../skills/desktop-pilot/references/desktop-task.md) · [感知订阅](../skills/desktop-pilot/references/streams.md) · [动作队列](../skills/desktop-pilot/references/runtime.md)

## 从旧版本升级

1. 建议同时更新控制端、共享端和配套 Skill。先保存工作，确认有备用连接方式再退出旧版。正在运行的共享不会自动切换到新版。
2. Windows 10/11 x64 请完整解压到新目录。Windows 程序未做 Authenticode 签名。Apple Silicon Mac 需要 macOS 14.2 或更高版本，退出旧版后从 DMG 拖入「应用程序」。Mac 包使用开发签名，未经 Apple 公证，可能需要重新授予录屏和辅助功能权限。
3. Windows 与 Mac 可在「关于 DesktopPilot」检查更新。客户端会校验[更新清单签名和包摘要](updates.md)。Linux x64 请下载 TAR.GZ，解压后在 DesktopPilot 目录运行 `./pilot_viewer`。
4. 按[安装指南](../skills/desktop-pilot/INSTALL.md)安装 Skill，重启对应的 Agent 或 MCP 进程，用 `desktop-pilot doctor` 核对工具路径。安装 Skill 不会自动授予桌面控制权限。
