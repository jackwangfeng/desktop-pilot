# 安装、连接和交接

## 工具定位

[获取 0.18.0](https://github.com/jackwangfeng/desktop-pilot/releases/tag/v0.18.0)。核对下载摘要并完整解压。Skill 只提供操作说明和启动器，不携带桌面程序、模型和凭据。Python 脚本仅使用标准库。将 DP 设为本技能目录内 scripts/dp.py 的绝对路径。

- Linux 可将解压得到的 DesktopPilot 目录放在 `~/.local/share/desktop-pilot/current`，或设置 `export DESKTOP_PILOT_BIN="/绝对路径/DesktopPilot/target/release"`。本机桌面使用已有的 X11/AT-SPI 桥接 socket。默认 Linux 发行包不提供 Windows 或 Mac 的本机窗口模式。
- Mac 在「应用程序」中保留整个 DesktopPilot.app。默认查找系统和用户 Applications。需要屏幕录制和辅助功能时，核对实际运行进程的系统权限。只复制 Mac 可执行文件会丢失配套框架。
- Windows 10/11 x64 在 PowerShell 设置 `$env:DESKTOP_PILOT_BIN = 'C:\Apps\DesktopPilot'`，指向解压后四个 pilot 工具所在目录。Win7 不支持。无需更改系统 DLL。没有 Python 时将 $DP 设为 scripts\dp.ps1 的绝对路径，用 PowerShell 执行 `& $DP doctor`。结构化请求可从管道传入，例如 `'{"op":"status"}' | & $DP agent --memory "$DB"`。长期双向会话可由父进程直接启动对应的 .exe。
- 显式设置的目录优先，配置错误时停止。未指定时还可发现源码仓库 target/release 或 PATH 上的完整工具集。使用 `doctor` 核对 bin。只使用可信的二进制文件。
- 在其他主机执行时，路径、窗口 ID、图形会话和权限以该主机为准。不要将邀请转发给未授权的第三方。

## 远程 AI

共享端创建 AI 窗口邀请并指定可读或可操作。把用户已提供的邀请保存在仅当前用户可读的文件，包含一行并以换行结束。不要写进 shell 历史、URL 参数或模型上下文。邀请通常只允许一个在线客户端。只需观察时可以直接执行以下命令，截图写入受限的临时目录。

```sh
umask 077
work=$(mktemp -d)
python3 "$DP" cli --invite-stdin observe "$work/window.png" < "$INVITE_FILE"
```

连续操作用 `python3 "$DP" cli --invite-stdin session`。用父进程先把邀请作为第一行写入 stdin，再逐条发送 JSON。多窗口邀请可先发 `{"op":"list_windows"}`，然后通过 `{"op":"select_window","xid":1}` 选择本次返回的编号，切换后重新观察。单窗口邀请不能自行扩展。Unix socket 使用 `python3 "$DP" cli "$SOCKET" session`。

MCP 客户端可启动 `python3 "$DP" mcp "$SOCKET"`。邀请模式用下列 POSIX 启动器，DP 与 INVITE_FILE 由调用环境指定。确保邀请文件仅有一行且以换行结束。

```sh
set -eu
{ cat "$INVITE_FILE" && cat; } | python3 "$DP" mcp --invite-stdin
```

先调用 tools/list。常用 remote_observe、remote_wait_for、remote_act_and_wait 和 remote_release，MCP 动作参数用 control_id。普通远控连接、AI 邀请和 MCP 工具的权限各自独立。

## 本机模式

- Windows 或 Mac 的单窗口使用 `cli --local XID session`。可用 `cli --local XID observe FILE.png` 读取图片。需要写入时将 `--write` 放在 session 前。
- Mac 前台 Chrome 使用 `cli --app web XID session` 或已授权终端的 `cli --local web XID session`。替换已有文本时只使用能同时校验原文的 Chrome 脚本。以下是用户明确授权编辑并保存后的示例，先核对锚点、原文、按钮和页面实际回执。

```sh
python3 "$DP" cli --app web "$XID" --write script < edit.json
```

```json
{"anchor":"编辑资料","steps":[{"op":"replace_text","name":"介绍","expected":"旧文","value":"新文"},{"op":"invoke","name":"保存"}],"receipt":"保存成功"}
```

- 整屏授权后可用 `cli --local list_displays` 和 `cli --local desktop --display KEY --write session`。按当前截图像素和左上角原点定位，不乘 DPI。观察后动作示例为 `{"op":"click","frame":"新帧","x":240,"y":160}`。每帧有效 15 秒，一次尝试即消耗。整桌面模式可用 move、click、drag 和 scroll。不要将这一模式当作窗口授权失败后的自动降级。
