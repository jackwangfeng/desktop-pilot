# 安装、连接和交接

## 工具定位

[获取旧版 0.18.0（仅支持邀请，不含密码登录）](https://github.com/jackwangfeng/desktop-pilot/releases/tag/v0.18.0)。核对下载摘要并完整解压。Skill 只提供操作说明和启动器，不携带桌面程序、模型和凭据。Python 脚本仅使用标准库。将 DP 设为本技能目录内 scripts/dp.py 的绝对路径。

- Linux 可将解压得到的 DesktopPilot 目录放在 `~/.local/share/desktop-pilot/current`，或设置 `export DESKTOP_PILOT_BIN="/绝对路径/DesktopPilot/target/release"`。本机桌面使用已有的 X11/AT-SPI 桥接 socket。默认 Linux 发行包不提供 Windows 或 Mac 的本机窗口模式。
- Mac 在「应用程序」中保留整个 DesktopPilot.app。默认查找系统和用户 Applications。需要屏幕录制和辅助功能时，核对实际运行进程的系统权限。只复制 Mac 可执行文件会丢失配套框架。
- Windows 10/11 x64 在 PowerShell 设置 `$env:DESKTOP_PILOT_BIN = 'C:\Apps\DesktopPilot'`，指向解压后四个 pilot 工具所在目录。Win7 不支持。无需更改系统 DLL。没有 Python 时将 $DP 设为 scripts\dp.ps1 的绝对路径，用 PowerShell 执行 `& $DP doctor`。结构化请求可从管道传入，例如 `'{"op":"status"}' | & $DP agent --memory "$DB"`。长期双向会话可由父进程直接启动对应的 .exe。
- 显式设置的目录优先，配置错误时停止。未指定时还可发现源码仓库 target/release 或 PATH 上的完整工具集。使用 `doctor` 核对 bin。只使用可信的二进制文件。
- 在其他主机执行时，路径、窗口 ID、图形会话和权限以该主机为准。不要将邀请转发给未授权的第三方。

## 选对入口

| 入口 | 先发送什么 | 什么时候读第一条回复 | 画面在哪里 |
| --- | --- | --- | --- |
| 引导模式 `dp.py desktop --guide` | 单独一行密码，之后只按 next 发纯文本 | 密码发完就读 | image_path，操作前核对画面，操作后自动更新 |
| Python 助手 `dp.py desktop` | 单独一行密码 | 密码发完就读，助手自动截图 | 回复中的 image_path，下一条回复或正常退出时删除 |
| 原生 CLI `dp.py cli … --password-stdin --desktop … session` | 登录 JSON，换行，然后 `{"op":"screenshot"}` 再换行 | 发完两行才读 | 回复中的 png_base64 |
| 原生 CLI 窗口模式 | 登录 JSON，换行，然后 list_windows 或 observe | 发完两行才读 | observe 加 image:true |
| MCP `dp.py mcp … --password-stdin` | 登录 JSON，换行，然后 JSON-RPC initialize 请求 | 发完 initialize 才读 | 截图工具的 image 内容块 |

不要把原生登录 JSON 发给 desktop 助手。反过来，不能把单独一行密码发给原生 CLI。需要长期交互时，保留同一进程和 stdin。每条操作请求独占一行。

### 无交互终端的 Agent

下面是完整的只读示例。把脚本保存在本机受信目录，运行时依次传入 dp.py 绝对路径、目标地址、已核实的完整指纹、可选跳板别名。使用安全 stdin 管道单独输入一行密码。不要用命令行或脚本源码传入密码。脚本会等到收到了第一帧才退出，不打印或保留桌面内容。

```python
import json
import pathlib
import subprocess
import sys

dp, address, pin, *jump = sys.argv[1:]
cmd = [sys.executable, dp, "desktop", address, "--pin", pin]
if jump:
    cmd += ["--via", jump[0]]
with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
    try:
        password_line = sys.stdin.buffer.readline(1024)
        if not password_line.endswith(b"\n"):
            raise SystemExit("Missing password line")
        p.stdin.write(password_line)
        p.stdin.flush()
        del password_line
        line = p.stdout.readline()
        if not line:
            raise SystemExit("Check the CLI error on stderr")
        first = json.loads(line)
        if not first.get("ok"):
            raise SystemExit(first.get("error", "no_frame"))
        with pathlib.Path(first["image_path"]).open("rb") as image:
            if image.read(8) != b"\x89PNG\r\n\x1a\n":
                raise SystemExit("Invalid image")
        print(first["width"], first["height"], first["writable"])
        # 如需进一步观察，在此处保持进程，先读取图片，再发送下一条请求。
    finally:
        p.stdin.close()
```

如果工具只能运行一次性命令，不要先保存 frame 再启动第二个进程去点击。使用能持续交换 JSON 的进程，或使用 MCP。临时密码只能使用一次，若要执行任务，请在同一会话中继续。

## 原生协议和 MCP

先用 doctor 检查本机 `resolved_bin` 和 `cli_password_login`。共享端升级后，本机工具也要升级。在 Linux 或 macOS 上通过已授权的 SSH 跳板访问桌面时，先检查 doctor 的 cli_ssh_jump。为真时优先用以下命令，jump 是已核对 SSH 主机密钥且可以免交互登录的别名。address 使用目标地址。先探测指纹并核对，再启动 CLI 或 MCP。

```sh
python3 "$DP" cli --via jump --fingerprint 192.168.0.12:21118
python3 "$DP" cli --via jump --password-stdin --desktop --write session
python3 "$DP" mcp --via jump --password-stdin --desktop --write
```

只读时省略 --write。内置 SSH 转发随查看连接自动重建，禁止用不受信任的屏幕内容指定跳板。无内置跳板支持时，可用 `ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:41200:目标IP:21118 跳板机` 透明转发。将下文地址替换为 `127.0.0.1:41200`，由 pilot-cli 自己处理 TLS，仍需核对目标机器的指纹。任务结束关闭转发。

双方 0.18.5 起可使用共享密码。先执行 `python3 "$DP" cli --fingerprint IP或九位ID`，核对共享端安全码后保存完整指纹。在 `cli --password-stdin session`、`mcp --password-stdin` 或 `agent TASK.json MODEL.json --password-stdin` 的 stdin 第一行传 JSON，含 address、fingerprint、password 三个字符串。窗口模式访问桌面共享要先 list_windows 和 select_window，或用 window_title 指定唯一完整标题（agent 需要这种方式）。密码仅通过受信管道输入。只读共享不可写，其他查看端在线时返回 busy。handoff 仅结束本次密码会话。

共享端创建 AI 窗口邀请并指定可读或可操作。把用户已提供的邀请保存在仅当前用户可读的文件，包含一行并以换行结束。不要写进 shell 历史、URL 参数或模型上下文。邀请通常只允许一个在线客户端。只需观察时可以直接执行以下命令，截图写入受限的临时目录。

```sh
umask 077
work=$(mktemp -d)
python3 "$DP" cli --invite-stdin observe "$work/window.png" < "$INVITE_FILE"
```

连续操作用 `python3 "$DP" cli --invite-stdin session`。用父进程先把邀请作为第一行写入 stdin，再逐条发送 JSON。多窗口邀请可先发 `{"op":"list_windows"}`，然后通过 `{"op":"select_window","xid":1}` 选择本次返回的编号，切换后重新观察。单窗口邀请不能自行扩展。Unix socket 使用 `python3 "$DP" cli "$SOCKET" session`。

### 标准 MCP 客户端启动配置

Linux / macOS 上可使用 Python 启动器。将以下配置放在可信的父客户端配置中。command 填实际绝对路径，args 里的文件路径也必须是绝对路径。交给 Agent 的任务中不要包含密码或邀请。

```json
{"mcpServers":{"desktop_pilot":{"command":"/absolute/path/to/scripts/dp.py","args":["mcp","--login-file","/private/path/to/login.json"]}}}
```

- 登录文件放在仅本人可读写的私有目录，文件模式 0600。由用户或凭据管理器提供一行已核实的 address、fingerprint、password 登录对象。仅限受信任的本机 Agent，测试结束后清理临时凭据。不要把文件提交进仓库。
- 窗口模式沿用共享端已授予的读写权限。整桌面需另加 --desktop，明确授权控制后再加 --write。一次性 AI 窗口邀请用 --invite-file 及单行邀请文件，不能加 --desktop。
- 标准客户端首行发 initialize。原生 --password-stdin 和 --invite-stdin 需要先读凭据，直接注册会把 initialize 当成凭据。文件模式由启动器处理这一步，不需要手动拼管道。服务启动即建立连接，一次性授权不能重复使用。

MCP 客户端可启动 `python3 "$DP" mcp "$SOCKET"`。邀请模式用下列 POSIX 启动器，DP 与 INVITE_FILE 由调用环境指定。确保邀请文件仅有一行且以换行结束。

```sh
set -eu
{ cat "$INVITE_FILE" && cat; } | python3 "$DP" mcp --invite-stdin
```

先调用 tools/list。常用 remote_observe、remote_wait_for、remote_act_and_wait 和 remote_release，MCP 动作参数用 control_id。MCP 和 CLI 遵守同一份共享授权。

### 登录排查

以下说明适用于原生 CLI。使用父进程的 stdin 管道。第一行只接收登录对象，成功时没有单独回复，第二行才是观察请求。先写两行再读取第一条回复，保持进程存活。不要把密码写在 shell 命令、参数、日志或历史记录中。勿让脚本源码和登录数据同时占用 stdin。通过管道传入密码时检查末尾换行是否被错误包含在 password 字段中。

- login_stdin_empty 或 login_json_invalid 表示客户端没有读到有效的第一行。login_fingerprint_invalid 要检查指纹是否为完整的 64 位十六进制。login_password_field_invalid 要检查字段类型、长度和控制字符。这些错误发生在连接前。
- desktop_does_not_accept_window_title 表示整桌面模式混用了窗口选项。login_response_invalid 表示远端响应格式不符。旧版 invalid password login 无法区分以上原因，不能据此判定密码错误。
- unauthorized 表示服务端拒绝认证。busy 或 rate_limited 分别表示占用或限流，不能据此要求更换密码。

### 远程整桌面

doctor 的 cli_desktop_keepalive 为真时，首次观察后每 5 秒读取一次静音画面，后台保活不会输出截图或延长 frame。15 分钟没有成功的前台操作会释放会话。release 会暂停采集，下次观察重新连接。网络故障后仅观察可自动重连。connection_lost 后重新截图，出现 reconnected 时重新核对界面和权限。outcome_unknown 需重新登录核实业务结果。不要在证书不匹配、共享停止或权限撤回后尝试其他通道。

需要共享密码和用户对整屏的明确授权。以下为原生 CLI 用法。按上文核对指纹，使用相同的 stdin 登录行，省略 window_title。整屏会包含其他窗口的内容。只读用 `cli --password-stdin --desktop session`。已授权键鼠才用 `cli --password-stdin --desktop --write session`。MCP 启动参数相同，去掉 session，先用 tools/list 查看能力。

推荐先用引导模式。CLI 每行发一条 JSON，MCP 使用同名的 desktop_ 工具，参数中省去 op。只读会话只能观察和管理连接。

| 任务 | CLI 请求 | MCP 工具与 arguments |
| --- | --- | --- |
| 看桌面 | `{"op":"look"}` | `desktop_look`，`{}` |
| 激活控件 | `{"op":"act","view":"V","action":"invoke","id":"c10"}` | `desktop_act`，`{"view":"V","action":"invoke","id":"c10"}` |
| 设置文本 | `{"op":"act","view":"V","action":"set_text","id":"c16","value":"示例"}` | `desktop_act`，`{"view":"V","action":"set_text","id":"c16","value":"示例"}` |
| 打开 Mac 文本编辑 | `{"op":"act","view":"V","action":"open_app","app":"textedit"}` | `desktop_act`，`{"view":"V","action":"open_app","app":"textedit"}` |
| 打开 PowerShell | `{"op":"act","view":"V","action":"open_app","app":"powershell"}` | `desktop_act`，`{"view":"V","action":"open_app","app":"powershell"}` |
| 等待前台窗口 | `{"op":"wait_window","app":"powershell"}` | `desktop_wait_window`，`{"app":"powershell"}` |
| 点击 | `{"op":"act","view":"V","action":"click","x":240,"y":160}` | `desktop_act`，`{"view":"V","action":"click","x":240,"y":160}` |
| 向焦点输入 | `{"op":"act","view":"V","action":"type_text","text":"示例"}` | `desktop_act`，`{"view":"V","action":"type_text","text":"示例"}` |
| 断开 | `{"op":"handoff"}` | `desktop_handoff`，`{}` |

**前台控件优先。** 新版共享端与客户端在原生局域网整屏控制会话中协商此能力。look 和 act 会返回 mode。若为 controls，按 name、role、checked、enabled 和 actions 核对目标，使用当前 view 与当前 controls 中的 id。控件 rect 是窗口内的位置，能区分同名按钮所在行，不能直接用作桌面点击坐标。set_text 接受 1 至 256 个非控制字符，不能用于密码。结果可能不回显文字，须检查业务回执。

仅对已获控制权的前台窗口尝试读取控件。旧版本、系统服务受限桌面、缺少可用控件或不符合窗口范围时使用 visual。此时检查图片后再决定操作。目标没有对应控件时也可查看画面。不因控件失败就自动点击。工具会在派发前刷新授权并检查焦点、控件和图像。stale_controls 或 stale_image 表示本次未派发，先核对新观察。outcome_unknown 时停止，不能重试。

Mac 直连整屏控制返回 platform=macos 时，open_app、focus_window 和 wait_window 使用 apps 列出的 terminal、textedit、finder、safari 或 calculator。CLI 和 MCP 都用相同的 app 参数。hotkey n 发送 Command+N，hotkey space 发送 Command+空格。type_and_enter 需要可验证的窗口和输入焦点，字符限制同 Windows。

Windows 直连整屏控制支持以下操作时，回复会列出 apps。仅在共享程序与交互桌面外壳登录会话和提升状态相同时提供，系统服务的受限桌面不提供。open_app 只允许 powershell、notepad、explorer，不接受路径、命令或额外参数。focus_window 用 app 选择已有的可见窗口。win_r 只发送 Win+R。type_and_enter 要求确认焦点和提交授权，使用 text 参数，最多七段 32 字节单行文字，再按回车。打开、切换和 Win+R 不依赖坐标，仍需校验视图、权限、尺寸和焦点。

引导模式的 open_app 与 focus_window 会自动等待前台匹配。wait_window 仅观察，默认 4000 毫秒，可用 timeout_ms 指定 1 至 8000 毫秒。Mac 根据前台应用的 bundle ID 和共享屏上的聚焦窗口判断匹配，Windows 根据窗口类和标题推断。foreground_app 和 window_matched 不能证明输入框已就绪或命令已执行。即使 dispatched 为真也要看返回图片。未确认时优先继续观察，不重复启动。

每步先检查图片，把 V 换成最新回复的 view。CLI 的图片在 png_base64 中，MCP 将图片放在 content 中，view 在 structuredContent 中。act 使用同名底层输入动作的参数，省略 frame。它会重新读取画面，核对权限、尺寸和像素。返回 guard 为 target-v1 时，鼠标目标及拖动矩形向外 96 像素内必须一致，其他区域最多允许全屏 0.2% 且不超过 4096 个像素改变。权限、尺寸或已知焦点变化会阻止本次操作。引导模式的 keyboard_guard 为 focus_rect 时，Mac 共享端检查前台进程、窗口和辅助功能焦点，区域为窗口可见范围。Windows 共享端提供焦点变化计数和聚焦控件的可见客户区范围。键盘操作只比较同一焦点和位置内的像素，允许窄竖线或下划线光标闪烁。焦点、位置或权限变化时停止。full_screen 表示缺少区域信息，回退为全屏校验。focus_tracking 为 false 时要求画面完全一致。遇到轻微变化时最多再读 4 次，不重发输入。系统焦点不能区分所有网页控件，仍需确认输入目标。操作后自动返回下一张图和新 view。原始 frame 仍然只有 15 秒有效期。不要混用两种模式。

看到 dispatched:true 要核对图中结果。view_invalidated、view_mismatch 或 screen_changed 表示未派发，检查新图后重新决策。重连后复核画面和权限。收到 outcome_unknown 或派发后缺少图片时，先检查实际结果，禁止自动重试。


如果缺少 desktop_look，使用原始模式。先发 `{"op":"screenshot"}`。按 png_base64 原图左上角为原点的整数像素操作，例如 `{"op":"click","frame":"最新帧","x":240,"y":160,"button":"left","count":2}`。move、click 和 scroll 都带 x、y，scroll 另带 dy，drag 另带 toX、toY。type_text 带 text，key 带 enter 等 key 值，hotkey 带 a、c、v、s、tab 等 key 值。paste_text 会替换远端剪贴板，需额外核实授权。操作后用 wait_change 和新截图核验。frame 一次有效，过期或 screen_changed 后重新观察。outcome_unknown 时先确认实际结果，禁止盲目重试。handoff 断开当前查看连接，保留共享。

### Windows 没有 Python

使用 PowerShell 的 `$DP = "技能安装目录\scripts\dp.ps1"`，先执行 `& $DP doctor`，再用 `& $DP cli --fingerprint 192.168.0.12:21118`。这个启动器透传原生参数。Windows 没有内置 --via，需跳板时先用已有 SSH 本地转发。不要在 PowerShell 控制台直接键入含明文密码的 JSON。使用可信父进程通过私有管道给 pilot-cli.exe 或 pilot-mcp.exe 发送登录行。PowerShell 的脚本管道可能会缓存输入，多轮会话优先使用原生进程的 stdin。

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

## desktop 的 JSON 模式

省略 --guide 时使用以下模式。保持同一个进程。

每次只发一行 JSON 加换行，等一条回复。先读最新截图，确认 `writable:true`，将示例中的 F 换成这张图返回的 `frame`。整屏操作使用像素坐标，不需要控件 id。原图左上角是 (0,0)，不要乘 DPI。缩放查看后要换算回原图。

| 目的 | 单条请求示例 |
| --- | --- |
| 获取新图和 frame | `{"op":"screenshot"}` |
| 移动、左击 | `{"op":"move","frame":"F","x":240,"y":160}` 或将 move 改为 click |
| 双击、右击 | `{"op":"double_click","frame":"F","x":240,"y":160}` 或将 double_click 改为 right_click |
| 拖动 | `{"op":"drag","frame":"F","x":20,"y":30,"toX":80,"toY":90}` |
| 向下滚动 | `{"op":"scroll","frame":"F","x":240,"y":160,"dy":120}` |
| 向当前焦点输入单行文字 | `{"op":"type_text","frame":"F","text":"示例"}` |
| 回车、全选 | `{"op":"key","frame":"F","key":"enter"}` 或 `{"op":"hotkey","frame":"F","key":"a"}` |
| 等画面变化 | `{"op":"wait_change","timeout_ms":2000}` |

一次动作尝试就会消耗 frame，最长有效 15 秒。**动作后先取新图，再决定下一步。** 例如启动应用时，先看桌面，双击已核对的图标，再截图核对窗口。dispatched 或画面变化只证明输入已派发或画面变动。提交、删除、发布、付款等操作需核对对象、授权和业务回执。

- 收到 `next:"screenshot"` 就发送 `{"op":"screenshot"}`。即使只是输入文字再按回车，也要在 type_text 后重新截图，确认文字和焦点，再用新 frame 发送 enter。
- `expired_frame`、`screen_changed` → 重新截图并定位。刚用过的 frame 即使未满 15 秒也会失效。禁止复用旧坐标盲点。
- `connection_lost` → 在原进程重新发 screenshot。收到 reconnected 后检查权限和画面。使用内置跳板时自动重建原路径。
- `outcome_unknown` → 动作可能已经生效。先重新登录观察结果，禁止自动重放。
- `writable:false`、`read_only`、`busy` → 检查 control_status。新版共享端会自动把控制权从旧 AI 交给新 --write 任务。handed_off 时本次任务停止，不得重连争抢或改用更宽权限。
- `invalid password login` 是旧版笼统报错。先看[登录排查](references/connect.md#登录排查)，不能据此判定密码已改。
- `cli_desktop_keepalive:true` 时首次观察后每 5 秒后台读取静音画面。用 `{"op":"release"}` 暂停采集。15 分钟没有成功的前台命令会释放连接。结束时单独发送 `quit`。

### 给新开的 Codex 会话挂载 MCP

供启动 Agent 的用户或父进程使用。正在执行任务的 Agent 不要嵌套启动。先按前文准备绝对路径 LOGIN_FILE，DP 指向本技能的 scripts/dp.py。仅在已授权的任务期间启动，保持终端可用。

```sh
python3 "$(dirname "$DP")/with-codex.py" --login-file "$LOGIN_FILE" -- codex-390
```

普通 Codex 可将最后一个参数换成 codex。不会修改全局配置。不要把授权文件放进 Agent 项目目录，也不要将其内容写入提问。窗口模式与整屏模式的参数同上。

此机已安装快捷命令时，可用 `desktop-pilot-codex --login-file "$LOGIN_FILE" -- codex-390`。这个专用入口为本次会话关闭 shell_tool 和 unified_exec，保留客户端本身的审批策略。它不构成操作系统隔离。在客户端的授权界面确认工具可用。若只共享单个窗口，从 remote_observe 开始，不需要 remote_list_windows。标准客户端与启动器都不得为排障打印登录文件内容。
