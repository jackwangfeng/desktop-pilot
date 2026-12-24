# DesktopPilot 0.5 · 查看和共享

需要直接查看远端窗口请使用 [0.6 局域网直连](direct.md)。本文描述本机、SSH 和 AI 操作模式。

macOS 和 Windows 版只启动一个 DesktopPilot 进程。Flutter 主窗口可以同时查看远端并共享本机。共享端按需加载，未开始共享时不创建共享监听。退出应用会断开共享。断开查看只关闭入站画面，正在共享的窗口需要单独停止。Web 版只支持查看。

## 第一次使用

- macOS 14.2 及以上的 Apple Silicon Mac，打开 DesktopPilot Live.app，点“共享本机”。内置测试不需要系统权限。要共享其他应用，请给合并版单独授予辅助功能和屏幕录制权限，然后重新打开。共享面板仍使用 AppKit。构建采用临时签名，未公证。
- Windows 10/11 x64（不支持 Windows 7），完整解压后运行 DesktopPilot.exe。保留同一目录中的 DLL 和 data。点“共享本机”，选择目标，再点“开始共享”。请保密面板中的临时链接。再次打开“正在共享”可以停止。发布包没有代码签名。
- 默认只共享一个窗口且只读。勾选“共享所有可见窗口”将授权客户端枚举并选择当前桌面上的可见应用窗口，包括之后新开的窗口。仅勾选“允许操作”才允许聚焦、输入和点击。共享端排除自身窗口，内置演示只暴露测试窗口。
- 当前可采集窗口最大 1600 × 1200。密码控件从结构化数据过滤，窗口图像本身仍可能包含敏感信息。关闭窗口或改标题后可能需要重新选窗。部分自绘窗口没有完整的辅助功能树。无法读取 UI Automation 时 Windows 仍可返回可用画面，控件表为空。

## 直连

没有公网中继，远程连接需事先建立 SSH 隧道。每个共享会话同一时间服务一个客户端。连接信息只提供给可信使用者。

如果共享端是 Mac，先开始共享，复制面板上的套接字路径。在 Linux 或 Mac 客户端运行以下命令，并将远端路径替换为实际值。

```bash
export PILOT_SOCKET=/tmp/DesktopPilot-实际标识/live.sock
scripts/mac-live.sh user@host --cli session
# 查看画面也可用 --web 或 --native，MCP 使用 --mcp
```

直接使用已安装的 Mac App 时，可先执行下面的转发，把打印出的本机路径填入主窗口。新建终端运行其他命令。

```bash
dir=$(mktemp -d)
echo "$dir/view.sock"
ssh -N -o ExitOnForwardFailure=yes -L "$dir/view.sock:$PILOT_SOCKET" user@host
```

Windows 客户端查看 Mac 时，在 Mac 上使用只读网关并转发其回环端口，保留相同端口号，将网关打印的完整 http 链接粘贴到 Windows 客户端。网关见 [构建说明](viewer.md)。

如果共享端是 Windows，假设其链接为 `pilot://127.0.0.1:51234#令牌`，可运行以下命令。将两个 51234 换成面板上的端口号。

```bash
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:51234:127.0.0.1:51234 user@windows
```

在另一台机器的原生查看器粘贴完整链接。也可以在 Unix 客户端另开终端使用以下命令。转接脚本需要 Python 3.11 及以上。

```bash
read -rs PILOT_URL
export PILOT_URL
scripts/windows-live.py --cli session
# --mcp 或 --web 同样适用
unset PILOT_URL
```

## AI 接口

Rust Agent、CLI 会话和 MCP 共用操作语义。CLI 每行一个 JSON，请用列出的真实 xid 替换下例的 123。单次 list_windows 适合检查，选窗需要在同一会话重新列举。

| CLI 请求 | MCP 工具 | 效果 |
|---|---|---|
| `{"op":"list_windows"}` | remote_list_windows | 返回授权范围、当前目标、窗口 ID、PID、标题、坐标 |
| `{"op":"select_window","xid":123}` | remote_select_window | 切换采集目标，不抢焦点 |
| `{"op":"focus_window"}` | remote_focus_window | 尝试将当前目标置前，系统可拒绝 |
| `{"op":"observe"}` | remote_observe | 读取窗口、控件树与帧凭证，MCP 同时返回 PNG |
| `{"op":"invoke","id":"控件ID","frame":"当前凭证"}` | remote_act | 点击，MCP 使用 control_id |
| `{"op":"set_text","id":"控件ID","frame":"当前凭证","value":"示例"}` | remote_act | 填写文本 |

控件表为先序列表，parent 指向父 ID，根为空，index 为同级顺序，depth 表示层级，container 表示容器。最多 512 节点和 24 层深度。列表只覆盖系统可访问的公开节点。远端保留系统句柄，客户端使用 ID。输入和点击前要重新观察，凭证单次使用，最长 15 秒。Windows 检测到编辑框焦点且像素有变化时会短暂重采样，仍要求逐像素匹配。

Rust 客户端用 control_base 确认上一次解码序号。服务端在更省流量时发送 control_delta，包含 upserts、removals 和可选的 order。客户端校验后重建全量列表，调用方无需手工合并。切窗、聚焦或失去同步时重新获取全帧。旧客户端可继续只传 base。Linux AT-SPI 共享端支持 --desktop 选项，仍需独立启动。

## 编译与验证

Mac 执行 `bash scripts/build-viewer.sh macos`，产物为 `viewer/build/macos/Build/Products/Release/DesktopPilot.app`。要测试内置双窗口，启动时设置 PILOT_SHOW_SHARE=1 并传入 --demo-session --demo-pair，然后在 Unix 客户端运行 `python3 tests/remote/mac_windows.py user@host`。该测试会修改演示窗口。

Linux 交叉编译 Windows 版需要 Flutter、MinGW-w64（含 C++ 编译器、静态 libstdc++ 和 libwinpthread）、NASM、Wine、Xvfb 和 Rust GNU Windows 目标。以下命令使用与本地 Flutter 引擎匹配的发布包，测试版本为 Flutter 3.38.7。

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --locked --release --target x86_64-pc-windows-gnu -p pilot-web -p pilot-windows --lib
sdk=$(dirname "$(dirname "$(readlink -f "$(command -v flutter)")")")
engine=$(cat "$sdk/bin/cache/engine.stamp")
mkdir -p target/enginewin
curl -fL "https://storage.googleapis.com/flutter_infra_release/flutter/$engine/windows-x64-release/windows-x64-flutter.zip" -o target/enginewin/engine.zip
unzip -o target/enginewin/engine.zip -d target/enginewin
bash scripts/build-windows.sh
```

产物目录为 target/windows-bundle。Windows 11 虚拟机已验证 WinForms 文本输入、按钮调用、状态回读和 Flutter 查看时开启共享。Wine 9 的跨进程 WM_PRINT 与 UI Automation 不完整，不能代替 Windows 系统验收。
