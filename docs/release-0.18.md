# DesktopPilot 0.18.0 正式版

2026 年 12 月 24 日发布，构建号 75。桌面端可独立使用，AI 功能按需启用。无需为远程桌面配置模型。

[Windows x64 ZIP](https://desktop.zzss.fun/downloads/DesktopPilot-Windows-x64-0.18.0.zip) · [macOS Apple Silicon DMG](https://desktop.zzss.fun/downloads/DesktopPilot-macOS-arm64-0.18.0.dmg) · [Linux x64 TAR.GZ](https://desktop.zzss.fun/downloads/DesktopPilot-Linux-0.18.0.tar.gz) · [SHA-256 校验文件](https://desktop.zzss.fun/downloads/DesktopPilot-0.18.0-all-SHA256.txt)

## 这次更新了什么

- 远程桌面支持在已授权的整桌面控制中使用本机剪贴板粘贴短文本。需要两端协议支持，单次最多 2048 字节。切换会话或失去焦点时取消待发送的粘贴。
- Windows 和 Mac 提供本机操作助手。预览操作并核对目标后再执行。命令行工具可独立使用，无需打开远程共享。
- [表单学习和回放](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/pilot-agent.md)支持更换参数和部分中英文改写。多步表单会核对按钮顺序。Mac 可按应用和网页身份隔离技能，显式开启自动迁移后，仅在单页表单唯一匹配时复用。字段别名有限，目标账号仍需人工核对。
- [本机长期记忆](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/task-memory.md)可选用 SQLite 保存任务摘要、笔记和事实，支持更正和删除。默认关闭。启用请求 ID 后，可防止同一技能目录下重复派发。出现结果未知时应先检查目标应用。
- [实时视觉决策](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/live-vision.md)可结合连续帧与授权控件位置。此能力仍处于实验阶段，需自行配置模型服务。截图可能含有敏感信息。涉及发送或提交时应独立校验目标，避免仅凭画面判断收件人。

## 安装和升级

退出应用会中断当前共享。若依赖远程连接，请先准备其他访问方式。Windows 和 Mac 可在「关于 DesktopPilot」中检查更新。升级后核对共享状态、设备安全码和权限。

- Windows 建议使用 Windows 11 x64。Windows 10 x64 需要 1607 或更高版本的系统接口，未覆盖全部旧版。**不支持 Windows 7**。出现 GetHostNameW 入口点错误时请勿替换系统 DLL。ZIP 内的程序未做 Authenticode 签名。将整个 ZIP 解压到新目录，从托盘退出旧版后运行 DesktopPilot.exe。
- macOS 14.2 及以上，Apple 芯片。使用玖陆零壹团队 Apple Development 开发证书签名，未经过 Apple 公证。系统可能阻止运行或要求重新授权。退出旧版后打开 DMG，将应用拖入「应用程序」。检查录屏和辅助功能权限。
- Linux x64 解压后在 DesktopPilot 目录运行 `./pilot_viewer`。包含命令行工具和实验性 X11 脚本，按需安装依赖。浏览器通过共享端生成的邀请使用 Web 查看器，不能共享本机。

[应用内更新](https://github.com/jackwangfeng/desktop-pilot/blob/v0.18.0/docs/updates.md)使用项目的 Ed25519 签名清单校验 Windows 和 Mac 包。此机制与操作系统的代码签名及公证相互独立。
