# 从 Linux 委派整桌面任务

用户明确授权操作整桌面并希望 DP 自己规划时使用。Linux 运行 pilot-cli 或 pilot-mcp，调用本地模型接口。远端使用 DesktopPilot 共享。先完成 SKILL.md 第 2 节的目标指纹核对，确认远端允许控制。运行 `desktop-pilot cli --help` 检查有 `--desktop-task`。不要把密码放进命令行、任务描述、配置示例、环境变量或日志。

## 当前 Codex-390 会话

只需打开应用时，调用一次下方命令。替换登录文件和跳板，用本次业务唯一的请求号。同一任务保持相同请求号。无跳板时移除 --via 及其参数。默认调用 127.0.0.1 的 28103 端口和 coder390 模型。

```sh
TASK="$HOME/.agents/skills/desktop-pilot/scripts/desktop_task.py"
python3 "$TASK" --via cam165 --login-file "$HOME/.config/desktop-pilot/83.login" \
  --write --open-app powershell --request-id open-83-example-001
```

登录文件由凭据管理器或本人提供，包含一行 JSON，字段为 address、fingerprint、password。address 使用目标电脑的 IP 和端口，例如 192.168.1.20:21118。fingerprint 是已经核实的完整 64 位十六进制证书指纹。仅使用当前用户拥有、权限 0600、无硬链接和符号链接的普通文件，传绝对路径。登录和任务配置分开保存。运行时不需要传密码给模型。此例只验证 PowerShell 进入前台。

## 让 DP 自己找控件、看图和切换操作方式

已有 Codex-390 会话直接调用 desktop-pilot-task。若命令不在 PATH，用上面的 python3 "$TASK"。用户给出目标后，从已授权的观察结果确定范围和可核验的完成标志，无需列出每个动作。标准输入传一行目标。下面是 Mac 测试窗口的示例，坐标和标签仅适用于该测试。访问 83 时额外加 --via cam165 并使用 83 的登录文件。

```sh
desktop-pilot-task --auto --anchor 'Hybrid Lab 167' --key right \
  --region 120 190 640 360 --live-bw --expect-label 'Verified DP-167' \
  --final-action Finish --request-id demo-hybrid-0001 --login-file "$LOGIN_FILE" --write <<'GOAL'
Press Start once, then click the center of the RED box in each of the two consecutive images. It changes location. Only after the status reads Both targets passed, press the right arrow key once. When Finish is visible, use the Finish control once.
GOAL
```

- 用 --app 指定允许的应用，可重复。自定义窗口可用 --anchor 指定可见且唯一的完整标签。范围内允许 DP 动态选择控件。只允许特定动作的任务用下面的固定配置。
- 用 --expect-label 指定新出现的唯一回执前缀，或用 --expect-app 核对前台应用。指定 --final-action 后，执行该动作就只观察。结果不明时先查回执，禁止盲目重发。
- 默认不传图。--region 指定屏幕像素的左、上、宽、高，授权该区域的模型视觉分析和点击。单独使用时按需截取单帧。需要滚动加 --scroll。按需重复 --key 或 --hotkey。--type-text 允许向焦点输入目标中包含的文字。
- 连续变化的界面可以加 --live-port 指定本地视觉服务端口，或加 --live-bw 通过 SSH 在已授权的 bw 主机启动临时 MiniCPM 服务。后者需要已配置的 mini-venv、离线模型和 GPU 0 至少 23 GiB 空闲显存。仅在允许将该区域发给对应服务时启用。DP 滚动采样，动作前重新核对画面，丢弃过期推理。它不保证固定视频帧率。
- 检查 verified、receipt 和 routes。discarded 记录丢弃的过期决定。只有从独立终端启动新 Codex-390 会话才加 --codex-390。CLI 与 MCP 共用同一任务执行器，固定配置也可以用 hybrid 对象声明 apps、anchor、controls、keys、hotkeys、type_text、scroll、region、live_port。

## 预先限定动作的多步任务

准备同样私有的任务文件。配置中的动作是可用选项。DP 自行决定顺序，每次更新控件和完成记录。提前用授权的只读信息确定目标应用和回执，需要控件时用已授权的 desktop_look 检查。释放自己的观察会话再委派。新版整桌面任务首次观察即自动接管旧 AI，结束时自动释放。收到 handed_off 时停止，不要重发任务或关闭别人的连接。

```json
{
  "request_id":"demo-form-0001",
  "goal":"在测试表单中将 City 填成 Paris，点一次 Preview 并核对回执",
  "model":"coder390","port":28103,
  "actions":[
    {"name":"City","anchor":"Demo form","target":"City","event":{"action":"set_text"}},
    {"name":"Preview","anchor":"Demo form","target":"Preview","event":{"action":"invoke"}}
  ],
  "final_action":"Preview",
  "expect":{"label_prefix":"Preview ready"}
}
```

将目标原文作为单行文本传入脚本。model 指向已获准接收任务和界面信息的服务。目标、动作名和回执不可含秘密。

```sh
python3 "$TASK" --via cam165 --login-file "$HOME/.config/desktop-pilot/83.login" \
  --desktop-task "$HOME/.config/desktop-pilot/demo.json" --write <<'GOAL'
在测试表单中将 City 填成 Paris，点一次 Preview 并核对回执
GOAL
```

- open_app、focus_window 的 event 另带 app。支持的应用以主机实际公布为准。其他动作必须限定前台 app 或唯一标签 anchor。requires 是执行前必须同时出现的唯一标签数组。提交条件应写进授权配置，避免只依赖模型判断。应用侧仍应校验业务约束。
- invoke 和 set_text 的 target 是精确控件名。无名输入框可用空字符串。重名按钮增加 row，指定同一行的唯一标签。只有同一行恰好有一个整数标签的数量按钮可设 repeat 为 true。其他动作每项至多一次。set_text 只能填写任务原文中的文本。
- 可预设 key、hotkey、type_text、type_and_enter、click、double_click、right_click、drag、scroll 的完整事件。模型不能自己拼接命令。切勿授权不受信任的命令或敏感系统操作。
- 默认向模型发送可用动作和匹配范围内的界面标签。仅在用户允许共享整屏图像且模型支持图片时，设置顶层 vision_app 为指定前台应用。需动态选点时给该应用的一项 click 动作设置 region，例如 `{"name":"选择画布点","app":"calculator","event":{"action":"click"},"region":[100,100,200,120]}`。区域用屏幕像素的左、上、宽、高表示。每轮只允许一个动态区域，范围外拒绝。图像是整屏，区域只限制点击。窗口相对坐标不能直接用作屏幕坐标。
- final_action 对应动作名。最后一步后只观察。expect 可写前台 app、唯一回执标签前缀 label_prefix 或两者。任务开始时回执已存在会停止。仅 ok 和 verified 均为 true 才报告成功。界面回执不能证明后端落库。

## 新开专用 Codex-390 与原生接口

从 Linux 终端运行上述脚本时追加 --codex-390 可启动独立临时会话，仅注册整桌面任务 MCP。它会返回工具原始报告和 outer_ms。已有会话直接使用脚本默认模式。若 PATH 已安装 desktop-pilot-task 快捷方式，可用它代替 python3 "$TASK"。

原生 pilot-cli 和 pilot-mcp 均支持 `[--via SSH_ALIAS] --desktop-task PROFILE --login-file LOGIN --write`。CLI 从 stdin 读一个 JSON 文档，例如 `{"goal":"打开 powershell 并核对前台应用"}`。MCP 只公开 desktop_run_task，调用名为 mcp__desktop_pilot__desktop_run_task，传相同 JSON。单窗口 --planner 见 [planner.md](planner.md)。

每次只执行一个任务。最多 16 次操作、16 次模型请求，规划循环约 120 秒超时。已明确未派发的非最终控件动作，界面稳定时允许重新规划，每步至多两次、整单六次。失焦、权限丢失、结果不明、未见预期回执时停止。禁止换 ID 或换通道重发。请求号在当前用户的 ~/.local/state/desktop-pilot/desktop-tasks 下登记，重复拒绝，登记本身不代表成功。actions 只列确认派发的动作。total_ms 包括 DP 连接、规划、执行和验证，outer_ms 另计外层会话开销。
