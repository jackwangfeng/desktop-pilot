# 一次委派一个远程表单任务

如果当前工具列表有 `desktop_run_task`，且用户明确要求填写并提交该表单，直接调用一次。工具说明列出自动读取的字段、需明确提供的字段及最终按钮。将用户目标原样传给 `goal`，不要先找文件、列资源或调用其他桌面工具。用户只要求查看、试填或不提交时不要调用。目标、按钮或授权不匹配时停止。

```json
{"goal":"把当前窗口的票号填入对应字段，点击一次 Verify 并核对结果"}
```

- 默认 `mode` 为 `auto`，命中已验证的技能就回放，未命中才请求配置的模型。设置 `"mode":"replay"` 时禁止调用模型，未命中返回 `skill_not_found`。
- 仅在工具要求 values 且有需要手动提供的字段时传 `values`，例如 `{"City":"Rome"}`。键为授权控件的确切名称。值必须由用户提供或明确授权，禁止猜测。由标签读取的字段不能覆盖。
- 只有 `ok=true` 且 `verified` 符合目标时报告验证通过。它只证明界面出现了预期回执，不能证明后端业务已落库。失败时报告错误，可能已部分写入。禁止自动重试、切换工具重发或更换请求 ID。
- `total_ms` 包含打开连接和首次观察，`elapsed_ms` 为技能执行阶段。两者都不含外部 Agent 的启动、思考或总结。回放的 `requests` 为零。

## 只传一句话

适用于已授权的单窗口表单。先配置下文的 profile、单窗口登录和本次提交的唯一 request_id。运行 `desktop-pilot doctor`，确认 `capabilities.goal_stdin` 为 true。例子中的控件名为 City、Team 和 Apply。在 profile 顶层添加下面两个字段即可使用中文别名，并让 MCP 只暴露 goal 参数。

```json
{
  "goal_only": true,
  "field_aliases": {"城市": "City", "团队": "Team"}
}
```

明确的表单任务可以直接执行，省去外层 Agent 的启动、推理和总结。下面的命令在 Linux 或 macOS 控制端运行，表单可以在 Windows 远端。

```sh
desktop-pilot do --login-file "$LOGIN_FILE" --planner "$PROFILE" --write '请把城市填成Oslo，团队填为Pine，点击一次Apply'
```

- `do` 强制启用完整指令解析。用 `-` 代替最后一个参数可以从标准输入读取一行，避免任务内容出现在进程参数中。登录信息始终通过私有文件传入。
- 每个手填字段恰好一次，最后明确点击授权按钮。中文值、含空格或标点的值请加引号，如 `团队填为“研发一组”，城市填为“深圳”，点击Apply`。英文字母、数字组成的单词可不加引号。字段名和别名区分大小写。
- 只识别限定的中英文句式。缺字段、重复字段、条件指令、未授权按钮或多余步骤会被拒绝。遇到不确定结果请先检查应用，禁止自动重发。此模式不支持 digits_from。
- 在 `do` 或 `goal_only` 模式下省略 profile 的 `model`，首次执行会按 `allow.set_text` 的顺序填入已解析的值，最后点击唯一授权按钮。报告显示 `planner=bound_fields` 和 `requests=0`。配置了模型时仍由模型规划首次操作。两种方式都要求应用回执才会保存技能。指定 `mode=replay` 时若技能不存在则停止。两次独立任务需要不同的 request_id。复用技能时保留同一应用的技能目录、授权、锚点和回执。
- `goal_only` 关闭时保留原有 MCP 和 task JSON 参数。只传原句的 MCP 模式请勿补写 values 或改写用户指令。

## 用 codex-390 一句话提交表单

在下方配置准备好后，可为一项明确授权的表单任务启动独立的 MCP 会话。

```sh
desktop-pilot-codex --login-file /absolute/private/login --planner /absolute/private/profile.json --write -- codex-390 exec --ephemeral --skip-git-repo-check '把当前测试窗的票号按对应标签填好，点一次 Verify 并核对结果'
```

在 `--planner PROFILE --write` 下运行 `codex-390 exec --ephemeral` 会自动引导。启动器为本次任务创建临时 CODEX_HOME，退出时清理。原有的个人配置、其他 MCP 注册和历史不会加载，工作目录和项目说明保持不变。需要沿用原环境时，在分隔符前加 `--inherit-home`。

交互式或非临时会话默认保留原环境。需要独立引导时用 `--write --guided -- codex-390`。这些选项仅适用于 codex-390 表单模式。整桌面控制不受影响。

请明确给出手填字段的值和提交意图。例如“把城市填成 Oslo，团队填成 Pine，点一次 Apply 并核对结果”。使用 `--goal TEXT` 时无需再给 exec 传任务，也不与 `--guided` 或 `--inherit-home` 混用。

工具位于服务 `desktop_pilot` 下，在 Codex 中用 `mcp__desktop_pilot__desktop_run_task`。不要用资源列表判断工具是否可用。选错工具、未收到结果或结果不明时停止，先核对应用与请求状态。

## 已授权的固定任务直接执行

如果启动方已经拿到任务 JSON、授权配置和私有登录文件，可以直接调用内置规划器。此路径无需外层模型选择 MCP 工具，适合脚本和有命令执行权限的 Agent。用 `desktop-pilot doctor` 检查 `task_stdin` 为 true。

```sh
desktop-pilot task --login-file /absolute/private/login --planner /absolute/private/profile.json --write < task.json
```

`task.json` 是上面的参数对象，只允许一个 JSON 文档，最大 64 KiB。也可使用 `--invite-file`。成功退出码为 0，任务失败为 1，输入或启动错误为 2。若没有完整结果，先核实应用状态。两个入口共用请求 ID 和技能库，不要在 MCP 失败后自动改用命令行重试。

## 由启动方配置

在 Linux 或 macOS 上运行 `desktop-pilot doctor`，确认有 `task_mcp`。使用单窗口可写邀请，或授权单窗口的密码登录。凭据单独保存在当前用户拥有的私有文件中，权限 0600。使用绝对路径。不要把密码或邀请放进提示词、配置示例或命令参数。

为每个目标设备和应用使用独立的私有技能目录。下面是 Windows 表单的启动配置示例。先根据实际控件的角色和名称调整授权，目录和模型也需替换为本机配置。

```json
{
  "skills": "/absolute/private/skills/app-a",
  "request_id": "job-20261225-0001",
  "model": {"provider":"adaptive","port":28103,"model":"coder390"},
  "anchor": ["push-button","Verify"],
  "allow": {"set_text":["Ticket number"],"invoke":["Verify"]},
  "digits_from": {"Ticket number":"Ticket "},
  "expect": {"name":"Verified","role":"label"}
}
```

`digits_from` 可省略。配置后仅匹配唯一、只读、角色为 label 的控件，内容必须为精确前缀加 1 到 64 位 ASCII 数字。每次提交前的观察都会重新检查，变化或歧义会停止。锚点必须在回执出现时仍存在。仅支持结构化控件和一个最终按钮，不能控制整桌面或按坐标操作。使用模型学习时会把目标、字段和控件信息发给配置的模型服务。支持 adaptive、discover、stream_form、openai。纯回放可以省略模型。

```sh
desktop-pilot-codex --login-file /absolute/private/login --planner /absolute/private/profile.json --write -- codex-390
desktop-pilot-codex --login-file /absolute/private/login --planner /absolute/private/profile.json --write --goal '填入当前票号，点一次 Verify 并核对结果' -- codex-390 exec --ephemeral
desktop-pilot mcp --invite-file /absolute/private/invite --planner /absolute/private/profile.json --write
```

仅当所有字段都由标签自动读取时，才使用上面的可选 `--goal` 快捷方式。它给 Codex exec 的任务补上完整 MCP 名称和单次调用说明，不改变模型。目标文字会出现在进程参数中，不要包含秘密。

配置可选的 memory 绝对目录后，本机记录任务结果及动作顺序，当前字段值和屏幕不写入记忆。adaptive 的 model 对象可加 review 对象，填写复核服务的 port 和 model。两路服务都必须获准处理当前任务。

每个进程接收一个任务。请求 ID 由启动方分配，使用 8 到 128 位英文字母、数字、下划线或短横线。同一业务请求保持同一 ID 和技能目录。首次写入前会持久登记，之后重启也拒绝重复派发。新任务才使用新 ID。模型不能改目标、权限、目录或请求 ID。MCP 调用期间可发送 notifications/cancelled，params.requestId 为原 tools/call 的 id。取消不回滚已执行的动作，先核对应用。
