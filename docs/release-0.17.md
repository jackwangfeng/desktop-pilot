# DesktopPilot 0.17.0 桌面预览版

[Windows x64 ZIP](https://desktop.zzss.fun/downloads/DesktopPilot-Windows-x64-0.17.0.zip) · [macOS 14.2+ Apple Silicon DMG](https://desktop.zzss.fun/downloads/DesktopPilot-macOS-arm64-0.17.0.dmg) · [Linux x64 TAR.GZ](https://desktop.zzss.fun/downloads/DesktopPilot-Linux-0.17.0.tar.gz) · [三平台 SHA-256](https://desktop.zzss.fun/downloads/DesktopPilot-0.17.0-all-SHA256.txt)

Linux 包含原生查看器、pilot-cli、pilot-mcp、pilot-agent 和实验性 X11 脚本。解压后进入 DesktopPilot 目录，运行 `./pilot_viewer`。Windows、Mac 的原有发布包与签名更新清单保持不变。各平台程序的实际能力以对应包为准。

[本机执行器](ai-client.md)、[模型调度器](pilot-agent.md)和[聊天技能](../skills/wxgw-chat/SKILL.md)的最新开发代码可从源码获取。聊天技能按需独立安装，桌面应用不会自行读取聊天内容。

## 从旧版升级

退出旧版会断开这台机器正在提供的共享，请在能恢复访问时操作。Windows 把 ZIP 完整解压到新目录，退出旧版托盘进程后运行 DesktopPilot.exe。Mac 先从 Dock 退出旧版，打开 DMG，将应用拖到「应用程序」并替换。Mac 版使用临时签名，未公证，可能需要重新授予屏幕录制、辅助功能或钥匙串访问权限。网站清单签名和 Apple 公证是不同的验证机制。

首次升级共享端后请核对一次新的安全码。升级前的临时密码和邀请不再可用。之后在同一系统用户下正常重启共享，固定密码和设备指纹仍可用于登录。

## 这版包含的改动

| 开发阶段 | 可验证的变化 |
| --- | --- |
| 0.15.36 | [固定设备身份](id-login.md)。普通共享复用证书，每次启动刷新会话令牌。 |
| 0.15.37 | Windows 自动共享在锁屏或休眠时关闭旧会话，桌面恢复后按原配置重新尝试。手动停止取消恢复。 |
| 0.15.38 | [设备通讯录](contacts.md)支持别名、分组、收藏和手动检查局域网服务。 |
| 0.15.39 | [签名更新](updates.md)支持启动时检查和可选自动下载，安装由用户确认。 |
| 0.15.40 | [文件传输](files.md)支持拖入文件、文件夹打包和单独确认的图片收发。 |
| 0.16 | 连续画面中遇到单个重复帧时保留编码选择，解码过慢时退回单帧。在原生客户端点底栏毫秒数查看读取、解码和图像准备耗时。 |
| 0.17 | [AI 多窗口授权](ai-client.md)允许在符合条件的可见窗口间切换、等待变化和交还控制权。默认单窗口、只读，多窗口权限会覆盖后续打开的符合条件的窗口。 |

## 验证范围

- 在 Windows 117 与 Mac 167 的独立临时目录启动发布包，分别用两个新进程验证实际 TLS 握手、指纹稳定、错误令牌拒绝、邀请令牌变化。另测了 Windows 收到托盘与退出、Mac 从 DMG 复制后启动。没有替换正在提供共享的应用。
- 在两个发布库上分别验证更新清单并拒绝被修改的内容。Mac 运行本版 Dart 更新器从官网检查并下载两个平台的软件包，验证包摘要和同版本不重复提示。
- AI 多窗口的跨进程回归使用隔离的 Linux GTK 应用与 TLS。等待使用共享端本地采样，桌面端不提供任意坐标控制。尚未完成真实 Mac AX、Windows UIA 多窗口的端到端对照。
- Windows 的暂停与重试已覆盖状态机测试。真实锁屏、休眠、显示器重插和 Mac 重新授权仍需要逐机验证。图片使用单独的文件邀请，Windows 位图不保留透明度。
- 0.15.35 的原生拖动抽测仅有 DesktopPilot 1 轮、RustDesk 2 轮完整数据，且存在输入干扰和缩放差异。没有满足[配对对测要求](latency.md)，也不能作为本版的性能结论。
