# DesktopPilot Live for Mac

合并版请先看 [DesktopPilot 0.5](combined.md)。以下说明仅适用于独立共享端。

独立共享端采用独立的 DesktopPilot Rust.app 标识，可与 0.2 版 DesktopPilot.app 共存。原版的系统权限不会自动沿用。见[混合编码与文字阅读模式](hybrid.md)。

Mac 端由 Rust 内核和 Swift 系统适配层组成，Linux 端负责查看和模型决策。已验证 Apple Silicon macOS 26.6.2。最低构建目标为 macOS 14.2。使用 Rust、Cargo 和 Xcode 命令行工具构建。

```bash
bash macos/build.sh
mkdir -p ~/Applications
test ! -e "$HOME/Applications/DesktopPilot Rust.app" && ditto "macos/build/DesktopPilot Rust.app" "$HOME/Applications/DesktopPilot Rust.app"
open "$HOME/Applications/DesktopPilot Rust.app"
```

本地构建使用临时签名，未经 Apple 公证。正常启动时不共享，默认只读，不安装后台服务。内置测试无需屏幕录制或辅助功能授权。勾选“允许操作”后点击“开始共享”，或在程序退出时运行 `open "$HOME/Applications/DesktopPilot Rust.app" --args --demo-session` 直接启用可操作的内置测试。仅此模式会在用户缓存中记录测试套接字路径。

在 Linux 客户端运行 `scripts/mac-live.sh user@host`，需要已配置 SSH 免交互连接和 [Live 客户端依赖](live.md)。增加 `--bw` 后按 F8 可以把测试窗口和控件交给 BW 模型。Esc 接管，Ctrl+Q 退出客户端。Mac 上点击“停止共享”结束远端会话。SSH 断开后仍可重连，直到停止共享或应用退出。

要共享其他应用，在 Mac 端停止测试，分别点击「屏幕录制」与「辅助功能」进行授权。若列表没有 DesktopPilot，点「定位应用」查看当前应用，在系统设置中点「＋」添加这个应用。必要时重启 DesktopPilot，刷新窗口列表，选择一个标题与位置可唯一匹配的窗口并开始共享。使用 Mac 界面显示的真实路径连接。

```bash
PILOT_SOCKET=/tmp/DesktopPilot-实际标识/live.sock scripts/mac-live.sh user@host
```

窗口与控件坐标采用屏幕点，窗口最大 1600×1200。外部窗口使用 ScreenCaptureKit 和 Accessibility，0.2 版授权后已在独立 AppKit 测试进程中验证跨应用截图、读取标签、填写文本、点击按钮及差分回传。内置窗口使用 AppKit 原生视图绘制与控件适配。仅操作授权窗口，截图可能包含敏感内容。Mac 采用整窗读取后计算无损差分，无 XDamage。SSH 套接字转发不对外监听 TCP 端口。

可在已转发测试套接字后运行 `PYTHONPATH=scripts python3 tests/remote/mac_check.py 套接字路径 已有输出目录`，验证首次画面、控件输入、过期动作拒绝、按钮操作及结果。

### macOS 更新后的权限

正式部署时将 `PILOT_MAC_SIGN_IDENTITY` 设为本团队指定的签名证书指纹，再运行 `bash scripts/build-viewer.sh macos`。后续版本沿用同一签名身份和 Bundle ID。未设置时使用临时签名，升级后旧权限记录可能无法匹配新程序。指定证书签名失败会停止打包。

若升级后列表里的旧条目无效，在对应的系统设置中只移除失效的 DesktopPilot 条目，再通过「定位应用」确认当前路径，点「＋」选择当前应用。允许后按系统提示退出并重新打开，检查「共享本机」里的录屏和辅助功能状态。已经通过的权限无需重置。

### 共享对话框回归测试

在已登录的 Mac 图形会话里完成 macOS 构建后，运行以下测试。测试只使用内置演示窗口及本机 Unix 套接字，不开启局域网共享。运行前先结束已有的内置演示会话。

```sh
bash scripts/test-mac-share.sh viewer/build/macos/Build/Products/Release/DesktopPilot.app/Contents/Frameworks/libpilot_host.dylib
```

测试检查重复打开、取消、共享、收起后继续读取画面、重新管理、Esc 和显式停止。关闭面板保留当前会话，退出应用、紧急停止及既有安全停止条件仍会终止会话。

运行 `bash scripts/test-mac-display.sh` 可单独验证最小化及 Dock 参数通知。测试使用内置窗口模拟会话，不更改真实显示器配置。

### 升级前检查和免录屏回归

在 macOS 构建时设置 `PILOT_MAC_UPGRADE_FROM="$HOME/Applications/DesktopPilot.app"`，打包脚本会验证新旧签名，并用已装程序的 designated requirement 检查候选包。也可以单独执行 `bash scripts/check-mac-upgrade.sh 旧程序.app 候选程序.app`。检查失败时保留原程序。通过检查只说明签名要求匹配，系统仍可能要求授权。临时签名迁移到固定签名时应预留一次人工授权。

在 macOS 或 Windows Git Bash 运行 `bash scripts/bench-preview.sh > preview.csv`。脚本使用合成的 1920 × 1080 高熵 RGB，经过真实编码、直连消息过滤、JSON 序列化、解码和逐像素检查，不启动共享或读取屏幕。每种场景交替测试 HD5 和 HD6 各七轮。测试直接设置预览计时器以消除调度抖动。输出记录重复帧与修复帧的包大小、编码及序列化耗时、解码及 RGBA 复制耗时。结果不含采集、网络、等待预览结束和显示器刷新。

### 拖拽安装包

在 Mac 上执行 `bash scripts/build-viewer.sh dmg`，完成构建后生成 `target/DesktopPilot-macOS-<架构>-<版本>.dmg`。如果已有签名的 DesktopPilot.app，执行 `bash scripts/package-macos.sh /path/to/DesktopPilot.app` 可以单独打包。脚本在临时 Python 虚拟环境安装锁定版本和哈希的依赖，离线构建可设置 `PIP_NO_INDEX=1` 和 `PIP_FIND_LINKS` 指向包含这些 wheel 的目录。打包后自动只读挂载，校验应用签名、主程序和「应用程序」快捷方式。该步骤不包含 Apple 公证。

双击 DMG，把 DesktopPilot 拖到右侧「应用程序」文件夹。升级前请先从 Dock 退出旧版，替换后从「应用程序」打开，再推出安装磁盘。退出会中断本机正在提供的远程共享。
