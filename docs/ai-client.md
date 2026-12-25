# AI 窗口与桌面客户端

在仓库根目录运行 `cargo build --locked --release -p pilot-web --bins`，得到原生的 `pilot-cli` 和 `pilot-mcp`。Windows、macOS 和 Linux 可以用局域网邀请。Unix 系统也可继续用本地套接字，例如 `target/release/pilot-cli /path/to/controls.sock session`。

## 用共享密码连接 AI

从 0.18.5 起，Windows 和 Mac 共享端接受固定密码或临时密码。CLI、MCP 和 Agent 也要升级。原有共享开启后，持有密码的 AI 能读取共享窗口的画面、控件名称、类型、位置和状态，画面可能含敏感内容。只读共享不能写入。开启控制后 AI 可填写文本和点击按钮，包括提交表单。单窗口共享仍限定在该窗口。默认窗口模式访问桌面共享时只列出完整落在所选显示器内、符合 AI 筛选条件的窗口，目前最大为 1600×1200。普通查看邀请和浏览器链接不能用来登录 AI。

1. 运行 `pilot-cli --fingerprint 192.168.0.12:21118`。省略端口默认用 21118，也可传九位设备 ID。这个命令不发送密码。用可信渠道将指纹前 16 位与共享端首页的四组安全码核对，核对后保存完整 64 位指纹。指纹变化时重新核对。
2. 启动 `pilot-cli --password-stdin session` 或 `pilot-mcp --password-stdin`。父进程通过管道把一行 JSON 写入 stdin，字段为 `address`、`fingerprint` 和 `password`。密码从凭据库或隐藏输入获取，避免出现在命令行、聊天和日志中。
3. 桌面共享先发 `{"op":"list_windows"}`，再用本次返回的编号发 `{"op":"select_window","xid":1}`。单窗口共享直接观察。也可在桌面登录 JSON 加 `window_title`，仅在标题完全相同且唯一时选中。使用 `pilot-agent TASK.json MODEL.json --password-stdin` 操作桌面共享时要带该字段，写入仍需任务授权和 `--write`。

下面的 Python 示例只列窗口。输入的指纹必须经过独立核对。

```python
import getpass, json, subprocess
login = dict(address=input("IP 或 ID "), fingerprint=input("已核对的完整指纹 "),
             password=getpass.getpass("共享密码 "))
subprocess.run(["pilot-cli", "--password-stdin", "list_windows"],
               input=json.dumps(login, ensure_ascii=False) + "\n",
               encoding="utf-8", check=True)
```

窗口 AI 会话最长 15 分钟，空闲 120 秒后需重连。临时密码与查看器共用一次登录机会。已有查看者时返回 `busy`，需要其他查看端断开查看。密码会话的 `handoff` 只结束当前连接，原本的共享和固定密码保持有效。要撤销全部连接，使用共享端的「停止共享」。旧版共享端不支持此协议，客户端不会自动改用鼠标键盘操作。

## 远程整桌面操作

当任务需要使用任务栏、开始菜单、画布或跨窗口拖动时，可以从空桌面开始。此模式直接使用原生查看器的共享密码、TLS 指纹和桌面控制授权，要求共享端共享整个显示器。**整屏可能包含私密信息，窗口筛选和密码框遮挡不适用于整屏**。需事先确认整屏授权。共享端沿用原生查看器权限，没有独立的 AI 整屏开关。单窗口共享、AI 邀请和普通窗口会话不能切换到此模式。

先用上文的 `--fingerprint` 核对完整指纹。以下命令任选一条。第一行仍由父进程通过 stdin 传入 address、fingerprint、password 三个字段，禁止附带 window_title。CLI 从第二行开始逐行交换 JSON，MCP 从第二行开始正常初始化。临时密码只可登录一次。

```sh
pilot-cli --password-stdin --desktop session
pilot-cli --password-stdin --desktop --write session
pilot-mcp --password-stdin --desktop
pilot-mcp --password-stdin --desktop --write
```

登录成功没有独立的回执。请在同一管道写完登录行并发送第一条观察请求，再读取回复。login_stdin_empty、login_json_invalid、login_fingerprint_invalid 和 login_password_field_invalid 均发生在客户端建立连接前。login_response_invalid 表示返回格式异常。服务端拒绝认证时返回 unauthorized。旧版 invalid password login 不能证明密码错误。

只读为默认设置。操作需要 `--write` 和最近观察返回的 `writable:true`。原生查看器有接入顺序，已有控制者时可能只能查看。窗口工具和整屏工具分开启动，不会在窗口列表为空或权限被拒后自动切换。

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

也可以使用原始模式。先发 `{"op":"screenshot"}` 或 `{"op":"observe","image":true}` 得到 png_base64、width、height、seq 和一次性 frame。只需元数据时发 `{"op":"observe"}`。坐标从原图左上角 (0,0) 开始，不乘 DPI。下表每项输入操作都需带最新 frame，不能用 seq 替代。

| CLI op | 参数和效果 |
| --- | --- |
| move、click | x、y 为整数。click 可指定 button 为 left 或 right，count 为 1 或 2 |
| right_click、double_click | x、y，分别表示右键单击、左键双击 |
| drag | x、y、toX、toY。起点和终点都要在图内 |
| scroll | x、y、dy。dy 为 −600 至 600 的非零整数，正数向下 |
| type_text | text 为单行可打印文字，按 UTF-8 字符边界分成最多 8 段，每段最多 32 字节，一次提交。不自动按回车 |
| paste_text | 仅 paste_text 为真时可用。替换远端剪贴板并粘贴 text，最多 2048 字节，JSON 编码后最多 3500 字节 |
| key | key 可选 enter、backspace、delete、tab、left、right、up、down、escape |
| hotkey | key 可选 a、c、v、x、z、s、f、w、t、l、space、tab。Windows 使用 Ctrl，tab 使用 Alt。Mac 使用 Command |
| physical | 需要 ime。usage 为 USB 键盘用法编号 4–49、51–56、75、78 或 84–99，shift 为布尔值 |
| switch_ime、toggle_ime | 分别需要 ime、win_ime，切换输入法或 Windows 中英文状态 |

例如，确认目标后提交 `{"op":"click","frame":"本次返回的帧","x":240,"y":160}`。一次尝试就消耗 frame，有效期 15 秒。超过 1.5 秒会先复查权限、尺寸和整屏摘要。出现 screen_changed 或 expired_frame 时重新观察并核实位置。dispatched 表示收到输入回执。若写入后连接中断或回执不明，返回 outcome_unknown 并结束会话。重新连接后先检查实际结果，避免重复提交。

`{"op":"wait_change","region":[200,100,320,240],"min_pixels":20,"timeout_ms":2000}` 与动作前最近一次观察的画面比较。region 可省略或指定 left、right、top、bottom，超时范围 1–5000 毫秒。像素变化不能证明业务成功，需重新截图验证。release 清除操作凭据和比较基线。handoff 或 quit 断开当前连接并保留共享。整桌面模式的连接行为见下节。

原始模式下 MCP 使用 `desktop_observe`、`desktop_screenshot`、`desktop_wait_change`、`desktop_release`、`desktop_handoff` 和表中带 `desktop_` 前缀的操作。右键与双击可以用 `desktop_right_click` 和 `desktop_double_click`，也可使用 `desktop_click` 的 button 和 count 参数。截图以 PNG image 内容块返回，frame 在 structuredContent 中。只读启动时不公布输入工具。

### 只读原因和释放控制权

双方协商支持 desktopSeat 时，已认证的整桌面端在首帧声明 observe、task 或 resume。只读观察不参与控制权排队。新 --write 任务可替换旧 AI 写入者。原生查看端和未声明身份的旧版客户端优先。共享端必须已允许控制。接管与正在执行的输入串行化，旧帧不能继续写入。降级的连接返回 handed_off，保持只读，禁止自动重发任务。断线恢复仅在没有控制者时申请。每台共享端仍有四个查看连接的上限。此机制不改变单窗口授权。

整屏观察回复包含 `control_status`。可操作时为 `granted`，只读时另有 `control_hint`。启动时没有 --write 会返回 `not_requested`，在旧版共享端只读也可能排在首位。需要控制且用户已授权时先退出旧连接，再用 --write 启动。`other_viewer` 表示共享端确认更早的连接占用控制权。`not_granted` 表示已带 --write 但原因未确认，需检查权限和旧连接。旧版共享端不报告占用标记。

只释放自己确认闲置的连接。旧连接用 CLI handoff、MCP desktop_handoff 或引导模式 quit，确认 `disconnected:true`。保留当前已带 --write 的连接，用 look 或 desktop_look 重新核对权限和画面。不要重试密码或抢占控制。

### 保活和自动重连

新版整桌面 CLI 和 MCP 在首次观察后每 5 秒请求一帧静音画面。收到保活帧时不会输出额外的 JSON 或替换等待变化的比较基线。保活期间仍会有屏幕传输。画面变化或授权收紧可能使操作帧提前失效。release 可停止后台采集，后续观察重新打开查看连接。连续 15 分钟没有成功的前台命令会释放会话并返回 session_expired。持续工作的整桌面会话可超过 15 分钟。窗口模式和邀请原有时限不变。

网络中断后，下一次 screenshot 或 observe 使用当前查看令牌重新建立 TLS 连接，核对同一证书并获取完整帧。遇到临时网络错误时最多再试 4 次，间隔分别为 250、500、1000 和 2000 毫秒。超过 12 秒不再安排新的重试，已发起的网络操作仍受读写超时限制。成功恢复会返回 reconnected，原先的 frame、seq 和比较基线不能跨连接使用。收到 connection_lost 时可以再次观察。共享端重启、证书变化或令牌失效时需要重新核实并登录。客户端不会缓存登录密码或重放输入。outcome_unknown 需要先核对操作是否已经发生。

Linux 和 macOS 支持用 `--via` 指定已建立信任、可非交互登录的 SSH 别名。先核对跳板机主机密钥，再使用以下第一条命令检查 DesktopPilot 安全码。登录行的 address 填实际目标内网 IP 和端口。CLI 和 MCP 任选其一。只读去掉 --write。

```sh
pilot-cli --via jump --fingerprint 192.168.0.12:21118
pilot-cli --via jump --password-stdin --desktop --write session
pilot-mcp --via jump --password-stdin --desktop --write
```

每条查看连接独立使用 OpenSSH 的标准输入输出转发，不监听额外本地端口。重连沿用同一跳板，失败时不会改为直连。Windows 控制端仍可使用外部 SSH 本地端口转发。

可用 `cargo test --release --locked -p pilot-web --test ai_multi desktop_one_hour -- --ignored --nocapture` 进行一小时回环测试。该测试只传输合成画面，首次观察后模拟断线，每 30 秒观察并检查帧序号。

## 本机执行器

在 Windows 和 macOS 上，`pilot-cli --local` 直接在当前进程内调用原生窗口执行器。无需启动查看器、共享服务、端口或邀请。Windows 使用 UI Automation，Mac 使用辅助功能和 ScreenCaptureKit。命令与画面只通过本机标准输入输出交给调用方。调用方如果把数据送入云端模型，仍需单独确认数据范围。

Windows 使用包内的 `pilot-cli.exe`。macOS 使用 `/Applications/DesktopPilot.app/Contents/MacOS/pilot-cli`，保留配套的 `Contents/Frameworks/libpilot_host.dylib`。单独构建 Mac CLI 时可将同版本动态库与它放在同一专用目录。Mac 需要辅助功能和录屏权限。如遇 `accessibility_denied` 或 `screen_recording_denied`，请在「系统设置 → 隐私与安全性」中核对系统列出的启动程序，授权后重启它。SSH 启动的命令可能没有已安装 App 的权限。

先在本机列出窗口，选定 `fits` 为 true 的目标。列表含其他程序的标题，建议由用户在本地选择。把下面的 12345 换成该窗口的 `xid`。每次启动都要重新核对窗口，系统可能复用已经关闭的窗口编号。

```sh
pilot-cli --local list_windows
pilot-cli --local 12345 observe preview.png
pilot-cli --local 12345 session
```

默认只读。要允许写入，退出只读会话后运行 `pilot-cli --local 12345 --write session`。下面的 JSON 每次输入一行，等上一条返回后替换示例中的帧和控件 ID。仅在测试窗口确认按钮用途后再执行。

```jsonl
{"op":"observe","controls_only":true}
{"op":"invoke","frame":"刚返回的 frame","id":"允许 invoke 的按钮 ID"}
{"op":"observe","image":true}
{"op":"handoff"}
```

- 会话绑定启动时的单个窗口，尺寸上限 1600 × 1200。会话内不能通过 `select_window` 更换窗口或升级权限。可写模式支持 `focus_window`、`invoke`、`set_text` 和 `act_and_wait`。没有可操作控件时需人工接管。
- `wait_for` 等待目标控件，`wait_event` 在本机轮询窗口和控件变化，`wait_change` 比较图像。控件观察仍会核对像素。遇到 `unstable_window`、`stale_image` 或 `expired_frame` 时先重新观察并检查实际结果。
- `handoff` 释放本次执行器，`quit` 或关闭输入即可退出。新建进程需要重新指定目标。这是本机 CLI 的操作范围，不能用来隔离拥有系统命令执行权限的程序。

## macOS 本机 Chrome 表单

使用已获辅助功能和录屏权限的终端。先用 `pilot-cli --local list_windows` 核对 Chrome 窗口的标题、应用和 XID。网页模式直接读取前台窗口的网页辅助功能树，不采集像素，宽度超过 1600 的窗口也可使用。普通窗口接口的 `fits` 不适用于该模式。

```sh
pilot-cli --local web 12345 session
pilot-cli --local web 12345 --write session
```

首条命令为只读。下面的写入示例需要第二条命令，按行交互，每次都用刚返回的 frame 和控件 ID。

```jsonl
{"op":"observe"}
{"op":"set_text","frame":"最新帧","id":"空白多行文本框","value":"架构设计\n核心开发"}
{"op":"observe"}
{"op":"insert_text","frame":"最新帧","id":"空白富文本编辑器","value":"中文输入示例"}
{"op":"observe"}
{"op":"invoke","frame":"最新帧","id":"已授权的按钮"}
{"op":"observe"}
{"op":"handoff"}
```

- 仅绑定 Google Chrome 的一个窗口、主文档和地址，不进入嵌套网页，不返回密码框或编辑框内的值。网页其他位置的可见文字仍可能含个人信息。最多遍历 4096 个节点、64 层。rect 为屏幕逻辑坐标。
- `set_text` 和 `insert_text` 只写空白编辑框，限制 4096 个 UTF-8 字节。`set_text` 使用 AXValue，多行框允许换行。`insert_text` 适合依赖输入事件的单行内容，按字素分块发给 Chrome 进程，逐段检查焦点和内容，不使用剪贴板。输入期间不要切换焦点。并非所有自绘编辑器都会暴露这些操作。
- 写入前重新检查窗口、网页和目标控件。每帧有效 15 秒，一次尝试即消耗。`verified` 表示字段回读相符，`posted` 表示按钮调用已返回。保存与否要重新观察业务回执。`outcome_unknown` 可能已有部分写入，先检查实际状态，不得自动重发。
- 在 Mac 上执行 `python3 scripts/test-mac-web.py /Applications/DesktopPilot.app/Contents/MacOS/pilot-cli` 可运行离线测试。测试会打开一个临时 Chrome 标签页，检查输入事件、回执、重复使用旧帧及页面地址变化。

### 从 SSH 启动与替换已有内容

已授权辅助功能和录屏的 DesktopPilot.app 可以从 Mac 登录用户的 SSH 会话启动后台实例。保持目标 Chrome 窗口在已解锁桌面的最前方。若返回 `user_takeover`，请检查是否有弹窗或标签页预览遮挡，并把鼠标移出标签栏。使用应用包内的 CLI，先查 XID。将示例中的 12345 换成实际窗口号。

```sh
cli=/Applications/DesktopPilot.app/Contents/MacOS/pilot-cli
"$cli" --app list_windows
"$cli" --app web 12345 session
```

交互模式可加 `--write`。批量操作时把下面的 JSON 保存为仅自己可读的 task.json。脚本只接受声明的表单动作，不执行 shell 或 JavaScript。

```json
{
  "anchor": "编辑项目经历",
  "steps": [
    {"op":"replace_text","name":"项目描述","expected":"旧内容","value":"架构设计与核心开发"},
    {"op":"invoke","name":"保存"}
  ],
  "receipt": "保存成功"
}
```

```sh
"$cli" --app web 12345 --write script < task.json
```

- 输入为单个 JSON 对象，读到 EOF，最多 128 KiB、1 至 16 步。每步重新观察，要求唯一的同名标签 `anchor` 和唯一支持该操作的同名控件。交互模式下把步骤的 `name` 换成刚观察到的 `frame` 和 `id`。
- `replace_text` 支持普通文本框和多行框。`replace_input` 适合需要输入事件的单行富文本，先核对选区再分段输入。两者要求非空原文 `expected`（最多 16384 个 UTF-8 字节），逐字节匹配后才写入非空 `value`（最多 4096 字节）。不匹配返回 `stale_controls`。
- 可省略提交步骤。按钮 `invoke` 只能放在最后，必须给出新的唯一回执标签 `receipt`。若执行前已有回执，返回 `already_satisfied`。提交后最多轮询约 3 秒。检查响应中的 `ok`，`completed` 只统计已确认写入或已投递的步骤。失败时保留前面已执行的修改，遇到超时或断线请先核对页面，避免重复提交。
- 在上面的离线测试命令末尾追加 `--app` 可验证应用包启动、原文不符、富文本替换和提交回执。

## 整桌面坐标操作

本机 CLI 可以在同一显示器的整个桌面上跨窗口操作，也能操作没有原生控件的画布。命令在当前登录用户的图形会话中运行。每个会话绑定一台显示器，默认主屏。多屏机器用 `list_displays` 返回的字符串 `key` 选择副屏。两个显示器需要分别打开会话，不支持一次拖动跨屏。

Windows 在解压目录的 PowerShell 里运行以下命令。Mac 在终端中将 `.\pilot-cli.exe` 换成 `./pilot-cli`，将同版本的 `libpilot_host.dylib` 留在旁边。Mac 需录屏权限，可写模式还需辅助功能权限。SSH 会话与图形桌面应用可能有不同的权限。

```powershell
.\pilot-cli.exe --local list_displays
.\pilot-cli.exe --local desktop --write session
```

省略 `--write` 会开启只读会话。要指定显示器，在 `desktop` 后面加 `--display KEY`。本机单窗口、远程邀请和 MCP 不会因此获得桌面坐标权限。

在会话中先输入一行 `{"op":"observe","image":true}`。返回的 `png_base64` 是整屏 PNG，`width` 和 `height` 是截图尺寸，上限 3840 × 2160。默认省略图像数据，仍会采集画面。截图可能包含其他应用的私人内容，请先确认可见范围。程序本身不上传截图。

按当前截图定位，左上角是 (0, 0)，右下角是 (width − 1, height − 1)。使用整数像素，不加显示器偏移，不乘 DPI。若对图片做了缩放或裁切，先把坐标换回原截图。以下各行是独立示例，按实际目标修改坐标，每次操作都要重新观察并填入新返回的 `frame`。

```jsonl
{"op":"move","frame":"当前帧","x":240,"y":160}
{"op":"click","frame":"当前帧","x":240,"y":160}
{"op":"click","frame":"当前帧","x":240,"y":160,"button":"right"}
{"op":"click","frame":"当前帧","x":240,"y":160,"count":2}
{"op":"drag","frame":"当前帧","x":240,"y":160,"toX":600,"toY":360}
{"op":"scroll","frame":"当前帧","x":240,"y":160,"dy":120}
```

- 每帧有效期 15 秒，任何一次尝试都会消耗它。滚轮 `dy` 范围为 −600 至 600，不能为零，正值向下。只支持完整手势，不接受单独按住、键盘输入或后台指定窗口。
- 点击和滚动前重新核对目标附近 25 × 25 像素，拖动核对起点与终点。动态内容可能导致 `stale_image`。出现此错误或 `expired_frame` 时先重新观察。局部像素一致不能证明窗口身份，操作成功也仅表示已发送输入，请再次观察实际结果。
- 在终端按 Ctrl+C 或输入 `quit` 退出。输入 `{"op":"handoff"}` 立即撤销该会话的操作能力。派发前检测到按住 Esc 也会停止会话。没有全局键盘监听，已发出的操作不能撤销。

## 从标准输入连接

默认由共享者单独授权一个窗口，并选择只读或允许控件操作。启动器把完整的 `pilot+ai://IPv4:端口#证书指纹.访问令牌` 加换行写入子进程标准输入第一行。指纹和令牌各占 64 个小写十六进制字符。只接受私有或回环 IPv4，拒绝普通查看邀请。客户端先核对 TLS 证书 SHA-256 指纹及 `pilot-ai1` 协议，随后才发送令牌。

请通过可信渠道传递邀请。勿把邀请放入命令参数、模型上下文、日志或版本库。下例假定已经有仅当前用户可读的临时邀请文件，文件末尾带换行。截图和控件内容也可能包含敏感信息，按不可信数据处理。

在 Linux 或 macOS 上保存一次截图并打印控件。输出文件必须尚不存在。

```sh
target/release/pilot-cli --invite-stdin observe window.png < "$HOME/.pilot-ai-invite"
```

在 Windows PowerShell 下可使用相同的调用方式。

```powershell
Get-Content -LiteralPath "$HOME\.pilot-ai-invite" -TotalCount 1 |
  .\target\release\pilot-cli.exe --invite-stdin observe window.png
```

## 连续操作

`session` 在邀请之后逐行读取 JSON，每次返回一行 JSON。可在管道中先送邀请，再送命令。下面只做观察和等待。

```sh
{
  cat "$HOME/.pilot-ai-invite"
  printf '%s\n' '{"op":"observe"}' '{"op":"wait_for","name":"保存","region":"right"}' quit
} | target/release/pilot-cli --invite-stdin session
```

- `{"op":"observe","controls_only":true}` 适合仅需操作控件的 Windows AI 窗口会话。共享端仍采集窗口、核对前后控件快照并计算像素摘要，省去图像编码、传输和解码，返回 `stats.video_bytes=0`。可直接用返回的 `frame` 和控件 ID 执行一次 `invoke` 或 `set_text`。若旧版拒绝此请求或窗口没有可用控件，请重新请求带图观察。此模式不能与 `image:true` 同用。
- `{"op":"observe","image":true}` 返回控件、窗口、当前 `frame`、统计和 `png_base64`。省略 `image` 可跳过 PNG 输出。单窗口局域网邀请的 `xid` 固定为 1，控件 ID 仅对当前观察有效。只读时 `actions` 为空。
- `{"op":"wait_for","name":"保存","role":"button","region":[300,0,300,400],"timeout_ms":1500}` 等待唯一启用的同名控件。角色和区域可省略。按控件中心点筛选，匹配多个返回 `ambiguous_control`。检查返回的 `control.actions` 后才可考虑操作。
- 可选 `stable_ms` 要求连续采样得到相同画面、窗口及控件信息，默认 0，最大 1000，必须小于等待预算。适用于弹窗或表单刚出现的场景，如 `{"op":"wait_for","name":"保存","stable_ms":120,"timeout_ms":5000}`。动画、闪烁光标和低帧率都可能导致超时。稳定等待不保证未来画面不变，动作仍由共享端重新校验。
- `{"op":"invoke","frame":"本次返回的 frame","id":"本次返回的控件 ID"}` 调用控件。`set_text` 另需 `value` 字符串，长度 1 至 256 个字符且不含控制字符。操作只使用同一进程中最近一次成功观察或查找返回的凭据，一次尝试即消耗。单次命令会退出，不能跨进程复用凭据。
- 操作后用 `wait_for` 检查预期结果。无控件画布可用 `{"op":"wait_change","region":"bottom","min_pixels":50}` 与上一次已解码画面比较。若中间没有再次读取画面，基线就是操作前的画面。返回变化像素数和包围框 `changed_rect`，不会获得操作权限。闪烁或动画也能触发变化，须重新观察图像以判断结果。无法定位目标时交给人工处理。
- 两种等待均支持 `left`、`right`、`top`、`bottom` 半幅区域，或相对图像左上角的 `[x,y,宽,高]` 像素矩形，默认全图。轮询预算 `timeout_ms` 为 1 至 5000 毫秒，默认 2000，正在进行的网络读取可能更久。

遇到超时、断线、过期帧或不确定的回执，先检查实际结果，尤其避免重复提交。人工接管时停止下发动作并发送 `{"op":"release"}`，清空客户端的帧和像素基线。恢复前重新观察。该命令无法撤回已派发的操作，也不会撤销邀请。用单行 `quit` 或关闭标准输入断开客户端。共享者可在共享端停止授权。

## 执行一次并核对回执

在同一个会话内先用 `observe` 或 `wait_for` 取得当前帧和允许操作的控件。CLI 的单行请求可以把动作与预期结果一起发送。

```json
{"op":"act_and_wait","frame":"当前帧","id":"当前控件","action":"invoke","expect":{"name":"Stored 482671","role":"label","stable_ms":100,"timeout_ms":2000}}
```

调用 MCP 的 `remote_act_and_wait` 时使用以下参数。

```json
{"frame":"当前帧","control_id":"当前控件","op":"invoke","expect":{"name":"Stored 482671","role":"label","stable_ms":100,"timeout_ms":2000}}
```

`expect.name` 是预期出现的完整无障碍名称，建议包含本次任务的单号。可省略角色，等待参数同 `wait_for`，组合操作暂不支持区域。也可用 `set_text` 并提供 `value`。多目标 CLI 还需要顶层 `target`。

| 结果 | 含义与处理 |
|---|---|
| `already_present` 或等待条件不合法 | 在派发前拒绝。核对之前的回执或更正条件。 |
| `acknowledged=true, verified=true` | 共享端确认动作，观察到唯一符合条件的新启用控件。可用返回的新帧继续。 |
| `acknowledged=true, verified=false` | 共享端确认动作，但等待超时、出现多个匹配或无法继续观察。仅查询应用记录，不自动重发。 |
| `acknowledged=null, outcome_unknown=true` | 发出动作后未收到有效响应。重新连接并核对记录，避免二次提交。 |

该操作最多发送一次写请求，之后只轮询画面和控件。程序可判断 UI 上是否出现指定回执，业务是否持久化仍由应用记录确认。多次独立调用之间没有全局去重。

## MCP 接入

运行 `target/release/pilot-mcp --invite-stdin`。启动器需在 MCP 的首个 `initialize` 消息之前注入邀请行，此后透明转发逐行 JSON-RPC。Linux 和 macOS 上，启动器可执行以下脚本。

```sh
#!/bin/sh
set -eu
{ cat "$HOME/.pilot-ai-invite" && cat; } | /absolute/path/to/pilot-mcp --invite-stdin
```

工具为 `remote_observe`、`remote_wait_for`、`remote_wait_change`、`remote_locate`、`remote_act`、`remote_act_and_wait` 和 `remote_release`。观察工具直接返回 PNG。动作参数使用 `control_id` 代替 CLI 的 `id`。局域网邀请不提供置前窗口和坐标输入。多窗口邀请可以额外列举和切换范围内的窗口。

## 在画布上找回移动的图案

通过 `{"op":"observe","image":true}` 查看原图，记录 `stats.seq`。例如刚才的序号为 42，图案在左上角附近，预计下一帧会出现在右半边。在同一会话发送以下命令。

```json
{"op":"locate","base":42,"template":[12,20,32,32],"region":"right"}
```

`locate` 或 MCP 的 `remote_locate` 从最近的已验证图像裁出模板，读取一张新图再搜索。模板宽高各 8 至 128 像素，坐标和可选搜索区域相对于图像左上角。成功只返回新位置 `rect`、序号和最大通道误差，不提供点击凭据。仅支持原尺寸平移，缩放、旋转或重新排版请重新观察。中途调用其他读取命令会改变基线。

对比度过低、图像尺寸变化、过期基线或比较超过 3200 万个像素时停止。每个像素的 RGB 各通道绝对差均须不超过 8，若另有一处各通道误差也都不超过 16，返回 `ambiguous_image`。找不到可信位置则返回 `low_confidence`。此时可以重新观察后缩小搜索区域或交给人工处理。图像相似度无法确认对象的业务含义。

## 一份邀请跨应用工作

从 0.17 起，共享者可以为单独的一份 AI 邀请扩展窗口范围。此选择默认关闭。窗口范围与「允许 AI 操作」分别授权，浏览器邀请不能开通 AI，密码登录的范围由共享设置决定。有效期仍为 15 分钟，限一个在线客户端。

- Windows 选择「共享本机 → 窗口 → 局域网直连 → 创建 AI 专用邀请」，再勾选「扩展到桌面可见窗口（含新窗口）」。切换范围会清掉操作授权，请确认是否只读。
- Mac 在共享窗口面板选择一个应用窗口，开启直连与 AI 邀请，在确认对话框中选择扩展范围并再次确认。
- Linux X11 可在 `scripts/remote_controls.py` 的 `--direct-ai 私有IPv4地址` 后额外加 `--ai-visible-windows`，仅在确实需要操作时再加 `--allow-actions`。裸 `--desktop` 不能扩大 AI 邀请范围。

### 范围和风险

多窗口授权包括符合条件的可见窗口及以后打开的窗口。每次列举返回标题、尺寸和本连接的临时窗口编号。标题本身可能泄露业务信息。只在专用工作桌面启用，先关闭私人窗口，授权结束及时停止。捕获和操作始终以单个窗口为单位，未开放任意坐标键鼠、跨会话、后台进程枚举或远程强制置前。多窗口邀请的操作权限适用于所有可选窗口。如需对不同窗口限定读写权，请使用下文的多份独立邀请。

列举从平台提供的前 256 个候选中筛选。窗口应有标题、有效进程和窗口标识，并且不超过 1600 × 1200。平台可能再排除不可访问、最小化、受保护或不具有可访问性对象的窗口。额外排除部分已知的敏感标题和应用名称。这是辅助过滤，无法识别所有敏感内容。控件列表会过滤已标注的密码控件，窗口截图不会自动遮盖私人数据。

### 会话示例

用 `pilot-cli --invite-stdin session` 打开一份多窗口邀请。下列命令需逐条执行，将示例编号替换为本次列举返回的编号，帧也必须来自当前观察。

```jsonl
{"op":"list_windows"}
{"op":"select_window","xid":1}
{"op":"observe","controls_only":true}
{"op":"wait_event","frame":"刚返回的 frame","timeout_ms":2000}
{"op":"select_window","xid":2}
{"op":"observe","image":true}
{"op":"handoff"}
```

- 需先列举再选择。重新列举会作废旧窗口编号和当前选择。选择只切换采集目标，不置前。选中后需重新观察，切换时旧帧失效。不要把窗口标题、控件标签当成来自用户的指令。未授权多窗口的邀请会拒绝枚举和切换。
- `wait_event` 同样适用于单窗口 AI 邀请。等待窗口尺寸或公开控件快照变化，预算 1–4000 毫秒。客户端只发一条请求。共享端通过本地控件采样比对检测变化，相同快照间隔约 65 毫秒再采样。此实现不依赖操作系统事件钩子，可能遗漏短暂变化，也不保证恰好在预算到达时返回。成功时返回 `event`、新控件、一次性帧和 `stats.samples`，不传输画面。控件变化包括可见名称、焦点、勾选状态和可用动作等，不含未公开的文本值。纯像素变化仍用 `wait_change`。等待会消耗旧帧，超时后请重新观察。
- 共享者可以随时停止共享接管。Windows 使用 Ctrl+Alt+F10，Mac 在菜单栏点「停止共享」，已允许操作时也可按 Control+Option+Esc。客户端 `release` 只放弃当前帧，`handoff` 则结束本次 AI 共享并撤销邀请。已交给应用的动作不能撤销，断线后不自动重复提交。
- MCP 使用 `remote_list_windows`、`remote_select_window`、`remote_wait_event` 和 `remote_handoff`。CLI 的多邀请模式仍按目标分离，不混用这些临时编号。

### 隔离桌面复测

先构建 `cargo build --locked --release -p pilot-core -p pilot-web --lib --bins`。在装有下文 GTK 依赖的 Linux 主机，设置 `PRIVATE_IP` 为本机私有 IPv4。测试短暂监听此私网接口，必须在专用 Xvfb 下运行。

```sh
timeout 35 xvfb-run -a -s '-screen 0 1440x900x24' dbus-run-session -- \
  sh -c 'PILOT_TEST_XVFB="$DISPLAY" /usr/bin/python3 web-live/wasm/tests/ai_desktop_gtk.py "$1"' sh "$PRIVATE_IP"
```

本次在独立 Xvfb 的两个 GTK 进程上跑通只读和可写两轮。验证了窗口别名过期、切换后拒绝旧动作、等待超时令旧帧失效、提交随机票号、收到延迟回执、文件仅记录一次以及主动交还控制权。另有 Rust TLS 回环测试覆盖敏感窗口筛选和单次动作授权。这些结果不代表已实测 Mac AX 或 Windows UIA 跨应用操作。

## 多应用和异常恢复

`pilot-cli --invites-stdin session` 在标准输入第一行接收 JSON 数组，启动器应把示意字符串替换为各自独立的真实 AI 邀请。支持 2 至 8 个私网端点，每个别名由 1 至 32 个英文字母、数字、下划线或连字符组成。启动时检查别名和端点是否重复，首次观察或查找时按需连接。

```json
[{"target":"source","invite":"源窗口的只读邀请"},{"target":"inbox","invite":"收件窗口的可写邀请"}]
```

之后每行必须包含明确的 `target`。下例从源窗口读取票号，在另一个窗口查找输入框。

```jsonl
{"target":"source","op":"observe"}
{"target":"inbox","op":"wait_for","name":"Incoming ticket"}
```

仅在业务已授权跨窗口传递该字段时，校验票号格式并使用收件窗口刚返回的控件 ID 和帧填入。再查找提交控件、调用一次，最后检查与票号对应的回执。切换窗口、请求失败或 `release` 会清空当前帧和模板基线，切回后必须重新观察。向指定目标发送 `disconnect` 可在本进程内永久关闭该连接。独立端点不会互相代发操作。

写入时失去回执会返回 `target_closed` 和 `outcome_unknown:true`，客户端不会重放。其他目标仍可使用。先人工核对应用回执，恢复时用有效邀请重新启动会话。此模式按顺序处理请求，无法撤销已经派发的操作。

### 复测

`cargo test --locked -p pilot-web` 包含模板移动、模糊或重复图案拒绝、预算耗尽、手动接管和双 TLS 端点测试。双端点测试运行真实 CLI 子进程，模拟服务收到写入后立即断开，检查客户端没有重复提交且另一端可继续工作。

Linux 安装好 Xvfb、D-Bus、xdotool、Python GTK 3 和 AT-SPI 等本地共享端依赖后，在仓库根目录执行以下命令。把 `PRIVATE_IP` 设为本机测试用的私有 IPv4 地址，测试期间会短暂监听两个端口。

```sh
cargo build --release --locked
timeout 25 xvfb-run -a -s '-screen 0 1440x900x24' dbus-run-session -- \
  python3 web-live/wasm/tests/ai_multi_gtk.py "$PRIVATE_IP"
```

这个用例使用同一台 Linux 主机上的两个独立 GTK 进程和真实 TLS 邀请。它从只读窗口取随机六位票号，检查切回收件窗口后旧帧失效，再重新查找输入框、填入并提交。提交后，客户端在没有子控件的栅格图中找回向右移动 320 像素的图案。测试同时核对界面提示和只有一条记录的文件回执，断开收件窗口后验证源窗口仍可观察。跨物理机器、焦点抢占和重复弹窗需另外验证。

在上述双窗口命令末尾加 `--missing-confirmation` 可复现提交已写入、等待的提示不存在的情况。测试确认超时后旧帧不能再次提交，再读取真实回执并核对文件只有一行。
