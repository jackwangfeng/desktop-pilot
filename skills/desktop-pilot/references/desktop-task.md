# 整桌面任务

## 分组和单次回执

先从最新观察的 controls 查找公开文字。context.groups 中 container 对应包围框，ids 为其中的控件。row 从左到右，column 从上到下。几何邻近只能辅助判断，分组和布局编号都不能直接用于执行。根据当前控件的 actions 选择操作。页面信息缺失时，先检查 controls_more。需要辨认细小状态时，依据 frame_rect 在全屏范围内选择局部截图。rect 是窗口相对位置。

以下命令假设已确认可用的桌面区域。观察后把例子中的 view 和 c2 换成新返回的值。

```sh
desktop-pilot session look --region 120 160 480 240
desktop-pilot session act <<'JSON'
{"view":"CURRENT_VIEW","action":"invoke","id":"c2","expect":"保存成功"}
JSON
```

MCP 使用 desktop_look 的 region 和 desktop_act 的同一份动作 JSON。expect 要求操作前的完整列表中没有该名称，操作后明确出现一次。它只核实这条页面证据。若 dispatched=true 且 verified=false，保留当前页面，检查实际结果，禁止再次提交。页面可能只提供图像时，省略 expect 并手动核验。

## 动作流

外层 Agent 根据当前截图、前台应用、控件名、角色、可用动作和状态规划。以下示例假定已核实 c1 是空的城市输入框，c2 是查询按钮，查询结果会新增一个名为“杭州天气”的控件。把 view 和 ID 换成实际观察值。MCP 的 `desktop_flow` 接收同一份 JSON。

```sh
desktop-pilot session flow <<'JSON'
{"view":"当前观察令牌","steps":[{"action":"set_text","id":"c1","value":"杭州"},{"action":"invoke","id":"c2"}],"expect":"杭州天气"}
JSON
```

结果包含最新画面、可用控件、已发送步骤数 completed 和动作清单 actions。返回新控件表时，control_changes 按编号列出新增和变化的行，并统计消失的编号数。只使用最新 view 和对应编号。

一次最多 8 个不同控件。只执行已授权动作，禁止在动作流中包含密码或验证码。每一步都要使用最初已看到的控件，控件失效、权限变化或结果未知就停。可省略 expect，此时需自行核实最新画面。expect 只能核对新出现的唯一控件名。若页面需要人工验证、出现新目标或只剩画面，重新观察后再规划。不要重发已发送的步骤。

## 如何读失败回执

例如，输入城市后页面重新加载，原按钮失效。以下是动作流返回的部分字段。

```json
{
  "ok": false,
  "error": "stale_controls",
  "completed": 1,
  "actions": [{"action": "set_text", "id": "c1"}],
  "failure": {
    "reason": "stale_controls",
    "execution": "partial",
    "step": 2,
    "retryable": false,
    "inspect": "returned_view"
  }
}
```

第一步已发送。检查返回的输入框和查询结果，确定是否还需要点击。原按钮的 ID 已失效。若在预检阶段发现第二个控件禁用，`step` 同样为 2，但 `completed` 为 0，`execution` 为 `not_sent`。

| 字段 | 如何决策 |
| --- | --- |
| `reason` | `control_disabled` 检查前置条件，`action_unavailable` 查看支持的动作，`control_not_in_view` 查看是否还有下一批控件。保留原有顶层 `error` 供旧客户端使用。 |
| `execution` | `not_sent` 未派发，`partial` 只派发了前几步，`sent` 已派发但结果未核实，`unknown` 无法确定是否送达。结果未知时仍需核对已确认派发的步骤。 |
| `step` | 能定位出错动作时返回，从 1 开始。核验阶段缺少回执时可能没有此字段。 |
| `inspect` | `returned_view` 直接检查返回视图，`look` 重新观察，`session` 检查会话是否仍可用。 |
| `evidence` | `receipt_missing` 时区分未匹配、多个匹配、控件表不完整及会话变化。没有看到回执也可能已经执行成功。 |

`retryable=false` 表示禁止原样重放。需要继续时，由调用方根据最新证据重新规划。网页返回 `controls_more=true` 时可连续续读。普通观察和局部截图都会回到第一批，建议先完成续读。

## 一句话委派

Linux 控制端的可写整桌面 MCP 提供 `desktop_run_goal`。仅传 `{"goal":"在当前网页点击“编辑资料”，在“城市”填写“杭州”，等待我确认，不要提交。" }` 即可。按原文传递授权目标，避免将本地登录凭据、密码或验证码发给模型。受限的 `--desktop-task PROFILE` 服务仍只提供预设任务。

已连接时使用以下方式。存在多个连接时加 `--id dp-…` 指定目标。

```bash
printf '%s\n' '在当前网页点击“编辑资料”，在“城市”填写“杭州”，等待我确认，不要提交。' | desktop-pilot session goal
```

也可以将单行目标从标准输入交给下列任一入口。文件应仅允许本人读取。

```bash
desktop-pilot-task --goal --session auto --write < goal.txt
desktop-pilot-task --goal --login-file "$LOGIN_FILE" --via "$JUMP" --write < goal.txt
```

- 本地模型为控制端 127.0.0.1 的 28103 端口上的 coder390。规划只传任务文字。执行器在本地核验界面，不把画面当指令。每个目标最多 12 步。仅在操作前允许修正一次无效计划。
- 支持打开列出的应用、匹配可见控件、在当前网页按文字点击、填写空的非密码字段、检查出现的文字和暂停。字段需要 Windows build 99 以上，自动切回唯一可见浏览器窗口需要 build 100 以上。多个窗口不自动选择。网页需已打开，站点可见文字不能证明域名。仅在确认页面和目标后委派。没有明确回执的点击会停止。
- `status=verified` 说明本轮计划核验通过，`needs_user` 需要人工输入或补充目标，`stopped` 表示停止。处理报告时同时检查 `actions`、`error` 和 `outcome_unknown`。已有写入时不要重发原任务。需要继续时只委派未完成部分。旧连接报 `guide_upgrade_required` 时重建自己的 guide。
- 默认在同一连接内阻止原文相同的重复请求。跨连接使用同一个显式 `--request-id` 或 MCP `request_id`，建议使用随机的任务编号，不含隐私信息。直接登录每次会新建连接。

用户明确授权操作整桌面并希望 DP 自己规划时使用。Linux 运行 pilot-cli 或 pilot-mcp，调用本地模型接口。远端使用 DesktopPilot 共享。先完成 SKILL.md 第 2 节的目标指纹核对，确认远端允许控制。运行 `desktop-pilot cli --help` 检查有 `--desktop-task`。不要把密码放进命令行、任务描述、配置示例、环境变量或日志。

## 浏览器视觉规划

Linux 控制端连接 Windows build 98 及以上时，先用 `desktop-pilot session look` 核对前台页面和 `browser_region`。允许在整个可见浏览器区域操作时用 `--browser`，无需猜坐标。范围可能包含工具栏。授权更窄时用已核实的 `--region`，DP 只取交集。旧共享端未报告范围时需要明确指定区域。

**优先使用网页控件** 在可写整桌面会话执行 `desktop-pilot session look`，核对前台浏览器和页面。若 `controls` 中出现 `web=true`，说明共享端已通过 Windows UIA 或 macOS AX 提取当前网页控件。标题栏、地址栏和密码框不属于这张表。允许操作整个浏览器时，优先让规划器按唯一名称和动作选取控件。只有 `actions` 含 `invoke` 才可触发，含 `set_text` 才可向空白非密码框写入。此路径不依赖 `browser_fill`。控件位置相对窗口，不能直接当作桌面坐标。每次观察后按新表选择，切页、重名、控件失效或结果未知时停止核实，不按旧编号重试。控件表只提供语义信息，截图仍可能含隐私。

**按占位文字填写网页输入框** 在 Linux 连接 Windows build 99 及以上时，先 `desktop-pilot session look` 核对页面和 `browser_fill=true`，再用 `desktop-pilot session fill '手机号' < 已授权的值文件`，或 MCP `desktop_fill_field(view,label,value)`。值从标准输入读取一行，标签取空输入框内部的可见占位文字，至少两个字。DP 在浏览器内定位唯一文字，核对网页控件和焦点，写入一次并回读校验。只支持空白、可编辑、非密码的字段。成功要求 `verified=true`，不会按回车或提交。不要把个人信息写入命令参数或日志。找不到、已有值、结果未知时停止并核实，禁止手填坐标或改发键盘输入。旧连接提示 `session_upgrade_required` 时重建该连接。多步规划的 `--type-text` 是权限开关，不接收参数。

查找文字用 `desktop-pilot session find '保存草稿'` 或 MCP `desktop_find_text`，只在本机识别当前浏览器画面，不点击。明确的单次文字点击优先在 `--auto --browser` 后加 `--target-text '保存草稿' --expect-screen '已保存'`。只点唯一可信的匹配，找不到就停，不调用模型猜位置。多步规划省略 `--target-text`。超时先查 `effective_region`、`actions` 和当前画面，不能据此推断网站拦截，禁止重放提交。

先确认当前窗口、页面和用户允许发给模型的像素范围。浏览器标签页标题、站点名称和屏幕像素文字都不等于控件标签。只有确认存在唯一的可访问 label 才用 --anchor。网页无控件时用 --browser。不要猜测或扩大区域。

已有新版可写手动连接时直接传 --session auto，多个连接时使用 session list 中的 dp-… 编号代替 auto。不要再传 --via 或登录文件。没有连接时先用已核验的私有文件启动后台会话，或者直接给规划器传 --login-file 和 --via。下面是本地样例，必须按当前网页重新确定区域和成功标志。

```sh
desktop-pilot session start --login-file "$LOGIN_FILE" --via cam165 --write
desktop-pilot session look
```

确认画面后再单独运行任务。示例只允许模型看指定矩形，未授予键盘输入。

```sh
desktop-pilot-task --session auto --auto --write --browser \
  --region 130 145 1020 440 --expect-screen 'Draft saved 6291' \
  --request-id exhibit-demo-001 <<'GOAL'
在展品设置测试页中将草稿设置为 Medium 尺寸和 Satin 表面。核对保存回执。
GOAL
```

### 文字定位与停止后的核对

在目标中直接写可见原文，例如“在草稿设置中选择 Medium，再选择 Satin，看到保存回执后停止”。不要根据截图猜坐标。DP 只扫描明确授权的矩形，优先使用可操作的原生控件。置信度足够、位置唯一且在用户目标中出现的文字可以作为 OCR 动作，模型选择名称，DP 在当前帧内计算点击点。重名、模糊或未匹配的文字不作为 OCR 动作。普通截图模式和浏览器连续视觉模式均支持。其他应用连续视觉模式保留原有实时路径。

- routes 中的 controls、ocr、screenshot、live 分别表示控件、文字定位、单帧视觉、连续视觉。ocr_passes 是本地识别次数，ocr_candidates 是最近一轮提供的文字候选数。screenshots 为 0 时仍可能已在本地做过 OCR。
- model_stopped 表示模型主动返回 stop，没有说明具体原因。stage 为 action_selection 时停在选动作阶段，为 vision 时停在看图阶段。先检查已派发动作和新画面，不要自动重发，也不要用另一种输入手段绕过停止。
- 文字遮挡、页面尚未就绪或区域不匹配时，先用 session look 检查。仅在明确没有派发、问题已解决且仍有授权时再发起修正后的任务。receipt_timeout 表示最后的输入已经发送，禁止重复提交。
- 文字定位依赖 Linux 控制端的 Tesseract 中英文语言包。没有可用 OCR 时普通任务仍可使用原生控件和已授权的视觉能力。要求 --expect-screen 时必须能做本地 OCR。

- 当前台被识别为 browser 或 safari 时才允许视觉操作。Windows build 97 支持常见 Edge、Chrome、Chromium、Brave 和 Firefox 窗口。应用识别无法证明网站身份，必须核实目标页面。只给 --region 且未给 --app 或 --anchor 时也按浏览器范围处理。
- --expect-screen 通过 Linux 上的 tesseract 和 chi_sim、eng 语言包识别授权区域。选择任务完成后才出现的唯一文字，至少两个字符。它不能证明服务端已经提交。已有、重复、文字无法辨认或结果不明时先检查页面，不能重发。--expect-label 仅匹配可访问控件标签前缀。
- anchor_missing 或 anchor_ambiguous 表示没有匹配到唯一标签。browser_not_foreground 表示前台不符合范围。看 actions、requests 和 dispatched 判断是否有过操作。没有获得操作范围时不会自动放宽限制。
- 在同一 Codex 线程、地址、证书、跳板和写入模式下，直接使用 --login-file 的普通任务也会优先复用存活的新版连接。复用后先 session look 获取新 view。结束时 session quit。--codex-390 会启动独立 MCP 会话，只在没有现有连接的独立终端使用。

## 当前 Agent 直接委派

只需打开应用时，调用一次下方命令。替换登录文件和跳板，用本次业务唯一的请求号。同一任务保持相同请求号。无跳板时移除 --via 及其参数。默认调用 127.0.0.1 的 28103 端口和 coder390 模型。

```sh
TASK="${DP_SKILL_DIR:-$HOME/.agents/skills/desktop-pilot}/scripts/desktop_task.py"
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

准备同样私有的任务文件。配置中的动作是可用选项。DP 自行决定顺序，每次更新控件和完成记录。提前用授权的只读信息确定目标应用和回执，需要控件时用已授权的 desktop_look 检查。复用可写会话时不需要先释放。单独新建的整桌面任务首次观察时可以接管旧 AI，结束时会自动释放。收到 handed_off 时停止，不要重发任务或关闭别人的连接。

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

## 页面判断

在 Linux 控制端上运行 `desktop-pilot session page` 或 MCP `desktop_page_state({})`。默认使用共享端报告的前台浏览器范围。若只读连接缺少范围，先看当前画面，确认浏览器位置后用 `desktop-pilot session page --region X Y W H` 或 MCP 的 `region` 数组限定像素区域。指定区域只约束 OCR，不裁切返回的桌面截图。该调用刷新一次画面，不点击、不向规划模型发图。与 look 一样，返回的画面可能含私人信息。更新前启动的旧会话需要换用新版。未取得控制权时遵守 control_status，观察结果不会授予控制权。

单次查询的 `page_state` 是当前画面的判断，`page_next` 给出下一步建议。自主目标的 `page_states` 还记录本次执行中的状态变化，不跨任务保存。状态只反映本地 OCR 读到的内容，不能证明页面身份、短信送达或登录成功。

| 状态 | 处理 |
| --- | --- |
| login_form、code_form | 看到登录或验证码相关文字。另行核对输入框和授权范围 |
| sending、signing_in | 等待新画面，不重复点击 |
| resend_available | 能看到重发文字。先核对操作历史，不自动重发 |
| countdown、code_sent | 请用户核对短信，可立即输入，无须等倒计时结束 |
| human_verification | 暂停，让用户在原页面完成验证。用户交回控制后重新观察 |
| failed、unknown | 核对错误或当前画面，禁止推断成功或重复提交 |
| account_navigation | 看到账号、浏览记录和收藏等导航入口，未确认登录 |
| account_visible | 同时看到账号区域和退出入口。另行核对目标网站与预期回执 |

`needs_user` 时看 `reason`。出现 `form_error`、`form_pending`、`signing_in` 或 `send_unconfirmed` 错误时停止写入，只观察后续状态。只有 `verified=true` 表示目标中的预定核验通过。
