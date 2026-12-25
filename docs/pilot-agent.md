# pilot-agent 开发预览

[规划器路线、任务取消与双模型配置](agent-sprint.md) · [分档测试、学习回放和运行命令](learning-comparison.md) · [长期记忆、查询与删除](task-memory.md)

`pilot-agent` 把任务、模型和执行授权分开。每个任务调用同目录的 `pilot-cli`，不启动远程共享。现有的 CLI、MCP 和 Flutter 查看器可独立使用。当前验证的是单个目标上的有限动作，尚不支持通用多应用规划。

## macOS 自动选择控件路径（0.18.0）

使用同一签名应用包内的新版 `pilot-agent` 与 `pilot-cli`。解锁桌面，把目标窗口放在最前方。确认窗口、页面及账号后，复制只读检查返回的 `target_key`。以下示例的 XID 和锚点需要按实际页面替换。

```sh
pilot-cli --app list_windows
pilot-agent --inspect-window 12345
pilot-agent task.json model.json --skills ./skills/account-a values.json \
  --anchor label Workspace --request-id operation-0001 --write \
  --target-key "$TARGET_KEY" --auto-window 12345
```

- 将上一步确认的键赋给 `TARGET_KEY`。它用于检测目标变化，不能替代用户授权，也不是一次性凭证。写入仍需 `--write` 和任务授权。每个独立业务操作用不同的请求 ID，同一业务的重试保留原 ID。
- `--auto-window` 根据窗口所属应用选择路径。正式版 Google Chrome 使用网页控件，原生应用使用辅助功能控件。已识别的其他浏览器及原生树中发现的 AXWebArea 会被拒绝。只允许 Chrome 时用 `--web-window`。两者均不切换到其他执行器重试，不支持附图、后台写入和断点恢复。
- 写入前核对窗口号、进程、启动时间、标题和目标范围。技能和任务记忆按网页完整地址或原生应用 bundle ID 的摘要隔离。网页查询参数或片段变化也会造成技能未命中。早期开发版没有地址绑定的网页技能需要重新学习。相同地址、相同标题下的账号或记录切换仍可能无法区分，按账号隔离技能目录并使用能区分记录的锚点。
- 当前仅支持空白框 `set_text` 与授权控件 `invoke`。替换已有内容仍需[带原文核对的显式脚本](ai-client.md#从-ssh-启动与替换已有内容)。出现 `target_changed` 时重新核实目标。遇到 `outcome_unknown` 或 `write_started=true` 的失败报告时先核查业务状态，避免重发。后者表示已进入派发阶段，不保证写入生效。
- Chrome 需要能提供网页辅助功能树。若遇到 `stale_controls` 请检查页面与辅助功能状态。测试脚本使用单独的临时 Chrome 配置并显式开启渲染器辅助功能。

### 复测

```sh
python3 scripts/test-mac-web-agent.py /path/to/DesktopPilot.app/Contents/MacOS/pilot-agent
python3 scripts/test-mac-native-route.py /path/to/DesktopPilot.app/Contents/MacOS/pilot-agent
python3 -B pilot-agent/tests/route_checks.py target/debug/pilot-agent
```

前两项在 Mac 上运行。网页测试先用固定动作生成技能，再删除模型配置、更换输入值和布局，检查旧目标键、不同文件地址、重复提交及提交后跳转。原生测试编译临时 AppKit 应用，核对应用侧回调次数和字段值。最后一项用模拟 CLI 和真实 Rust Agent 做故障注入。以上均不衡量模型自主决策能力。

## 运行

```sh
cargo build --locked --release -p pilot-web -p pilot-agent --bin pilot-agent --bin pilot-cli
target/release/pilot-agent --capabilities
cargo test --locked -p pilot-agent
```

`--capabilities` 列出当前平台实现的上限。每次派发还要检查任务允许的范围、启动参数、实际控件能力与宿主权限。报告中 `writable` 只表示调用方请求了写入。请勿将未经检查的任务文件直接交给可写会话。

```sh
pilot-agent TASK.json MODEL.json [--write] [--images] --window XID
pilot-agent TASK.json MODEL.json --write --images --desktop [KEY]
pilot-agent TASK.json MODEL.json [--write] [--images] --invite-stdin
pilot-agent TASK.json MODEL.json [--write] [--images] --socket /absolute/path/to/live.sock
```

前两种目标在 Windows 和 macOS 可用。Unix 套接字使用本地绝对路径。单窗口邀请从标准输入首行读取，不能放到模型配置和命令行中。Mac 同时保留配套 `libpilot_host.dylib`，按[本机权限说明](ai-client.md#本机执行器)配置。整桌面模式的 `KEY` 来自 `pilot-cli --local list_displays`。窗口会话不会自动升级为整桌面权限。

## 自动学习与回放

### 自动匹配技能库

使用 `--skills` 后，调用方只指定本地目录。下面的命令沿用后文表单示例的任务和参数。

```sh
pilot-agent task.json model.json --skills ./my-skills values.json --repair --write --socket /absolute/path/to/live.sock
```

- 首次运行用唯一的 `heading` 作为页面标识。没有唯一标题时，加上 `--anchor ROLE NAME` 明确选择，例如 `--anchor label 'Offline lab'`。页面标识在回执出现时也要存在。请按账号和设备隔离技能目录，标识无法证明登录身份。
- 匹配时把目标语句里的参数值换成字段标记，再结合授权范围、目标类型、回执和页面标识选择技能。值需要可区分，重叠的参数会被拒绝。先查原有参数化目标（`skill_match=exact`），未找到再尝试下述表单匹配。多项命中会停止。命中时无需读取模型配置。
- `--repair` 允许在第一次写入前发现控件缺失、角色变化或视觉目标消失时调用模型重学。原有页面标识、权限和回执仍须符合要求。单阶段控件修复要求授权的最终按钮唯一且与旧流程一致。多阶段修复逐步核对原来的按钮名称和顺序，禁止增加、替换或跳过按钮，纯填写流程也不允许增加按钮。关闭修复时布局变化会停止。回放途中失败、提交结果未知或回执超时都不会自动重试。
- `skill_mode` 为 `learn`、`replay` 或 `repair`。成功修复后才添加更高的 `skill_revision`，旧版本保留。可在停止使用时把最新版本移出目录以回退。执行成功但未保存时检查 `skill_error`，存储目录须支持硬链接。避免并发执行同一提交任务。回执只验证定义的界面结果，不能保证外部服务幂等。

### 中英文表单复用（0.18.0）

`skill_match=form` 表示按表单结构索引。结合 `skill_mode=replay` 才能确认复用了技能。例如首次指定 `Fill City with Rome then Apply` 和 `{"City":"Rome"}`，再次指定 `请把City填为Oslo，然后点击Apply。` 和 `{"City":"Oslo"}`。页面锚点、作用域、字段名、按钮、授权及回执仍须匹配。回放沿用已验证的步骤顺序，用本轮参数填值。

仅支持能完整解析的无条件任务，要求先显式绑定 1–7 个字段，每个字段恰好一次，再依次指定全部授权按钮，每个按钮恰好一次，总计最多 8 步。不支持桌面坐标模式、任意同义词或翻译控件名。否定、额外条件和歧义不会触发表单泛化。原有技能不会自动迁移。未命中时仍可能调用模型学习，无法读取模型配置时会停止。

多步示例 `Fill Query with tea then Preview then Finish` 与 `请把Query填为coffee，然后点击Preview，再点击Finish。` 可以复用同一流程。按钮顺序参与匹配。学习时模型提出跳步会在该按钮派发前被拦截，已填内容会保留。回执提前出现会中止学习。改成先 Finish 再 Preview 会产生不同任务，未命中时仍可能调用模型。不要依靠技能匹配来限制模型的操作权限。

### 自动查找并迁移单页表单

`--auto-transfer` 让调用方省去来源文件和映射文件。它沿用当前任务的授权、参数和目标窗口键，会实际填写并提交。请先核实目标页面和登录账号，只使用可信的本地技能库。

```sh
pilot-agent --inspect-window "$XID"
pilot-agent task.json unused-model.json --skills ./my-skills values.json \
  --auto-transfer --anchor label Workspace --request-id "$REQUEST_ID" \
  --write --target-key "$TARGET_KEY" --auto-window "$XID"
```

1. 优先回放目标已有技能，已有索引但页面标识不符时停止。仅当目标索引不存在才扫描其他应用或网页，每个索引和锚点组合只看最新修订。
2. 来源必须是单按钮的结构化表单，页面标识、按钮名和回执须与目标一致。匹配忽略英文大小写和多余空白，使用本地中英文字段别名表。支持城市、国家、公司、团队、部门、姓名、邮箱、邮编、电话、草稿和目的地。City 能对应城市，不能对应 Billing City 或 Destination。不会按控件位置猜测字段。
3. 候选唯一时按来源顺序和目标新值执行，派发前检查角色、唯一性和授权。只在取得回执后保存目标技能。首次迁移报告包含 `skill_mode=transfer` 和 `automatic_transfer=true`。仅在无模型配置下也能完成的流程使用此选项。
4. 无匹配返回 `no_matching_form`，多个候选或目标别名冲突返回 `ambiguous_transfer`。均不写入，不调用模型。此选项与显式迁移、修复和恢复互斥。多页流程仍限原作用域内回放。

对于业务专用字段，可在上述命令的 `--auto-transfer` 后加 `--field-aliases fields.json`。例如 `[["Team","业务小组"],["订单编号","Order ID"]]`。只读可信调用方提供的文件，别名双向生效。最多 32 组，每组 2 至 8 项，每项最多 256 字节。规范化后重复、分组重叠或合并两个不同的内置概念时返回 `invalid_field_aliases`。别名只用于本次发现来源，成功保存的目标技能使用目标字段名，此后回放不再需要该文件。按钮、页面标识、回执和授权范围不能通过词表修改。

167 的隔离 Chrome 单次实测中，删除模型文件后，从 City 自动迁移到新网页的城市字段用时 199 ms，换值回放 185 ms。相同来源出现两份和 Billing City 无匹配两项均被拦截。计时为 agent 报告的 elapsed_ms，不能用来估算跨应用的通用性能。

### 显式迁移单页表单

默认按应用或网址隔离。若要把一个已验证的单页表单迁到另一个目标，用 `--transfer-form` 指定可信的本地技能库条目和字段映射。这里只接受技能目录中的 controls 格式，来源和目标都必须具有应用或网页身份。不能用普通窗口、socket、整屏或单文件模式导出的技能替代。

例如源字段为 City，新页面为 Destination，目标任务为 `Fill Destination with Kyoto then Apply`，授权填写 Destination 并按 Apply。源技能的按钮名称、控件角色和回执须与新页面一致。先检查新窗口，确认页面和账号，再使用返回的目标键运行。

```sh
pilot-agent --inspect-window "$XID"
printf '%s\n' '[["City","Destination"]]' > fields.json
printf '%s\n' '{"Destination":"Kyoto"}' > values.json
pilot-agent task.json unused-model.json --skills ./my-skills values.json \
  --transfer-form "$SOURCE_ENTRY" fields.json --anchor label Workspace \
  --request-id "$REQUEST_ID" --write --target-key "$TARGET_KEY" --auto-window "$XID"
```

- 字段映射必须一一对应，保留原名也要显式列出。仅迁移填写顺序和控件角色，目标任务提供所有新值。调用方负责确认两侧字段的业务含义。
- 必须指定目标页面标识和唯一请求 ID。目标已有匹配索引时拒绝迁移。此模式不调用模型，不兼容修复、续做或字段恢复。校验失败不会切换到学习模式。
- **迁移会实际填写并按下按钮。** 首次写入前的拒绝允许修正后用同一 ID 重试。开始派发后应核对实际结果，禁止换 ID 盲目重试。取得回执后检查 `skill_saved`，确认保存成功后，后续新任务直接使用目标技能库即可。
- 167 的隔离 Chrome 验收见 `scripts/test-mac-web-agent.py`，覆盖错误映射、换网页、重放、重复请求和提交跳转。原生应用到网页的组合由 Rust 模拟执行器覆盖。

### 纯视觉技能

面向 Windows、macOS 本机桌面，当前每个技能学习一次点击。以下像素位置仅适用于隔离测试画布，实际使用前按目标截图重新指定点击授权矩形、回执像素和固定页面标识。

```sh
echo '{}' > empty.json
echo '{"goal":"Click Preview once","allow":{"click_rect":[120,150,740,230]},"expect":{"x":50,"y":420,"rgb":[0,255,0]}}' > preview.json
pilot-agent preview.json model.json --skills ./visual-skills empty.json --visual-anchor 60 60 --images --repair --write --desktop
```

选择一个固定且有细节的图标中心作为 `--visual-anchor X Y`，后续可省略此参数。Rust 校验固定位置的 25×25 图案，再在授权范围内寻找唯一匹配的点击图案，允许平移。图案完全一致才回放，缩放、主题或字体变化可能需要重新学习。标识变化、重复图案、细节过少都会停止。技能只存图案摘要、少量颜色采样和标识坐标，模型在学习或修复时可收到完整截图，请确认目标和模型服务可信。

OpenAI 兼容模型默认返回原图像素坐标。对使用 0–1000 坐标的模型可在模型配置中增加 `"normalized_clicks":true`，Rust 会先转换为像素再检查授权区域。点击范围和回执仍然使用原图像素。

### 手动指定技能文件

对可重复的单窗口流程，调用方为每种流程指定一个本地技能文件和一个稳定的页面标识（控件角色和名称）。首次运行会实际执行任务，收到预期回执才保存步骤。后续运行同一条命令时，文件存在就直接回放，无需加载模型配置。每一步都从当前控件树重新查找目标，字段换位置也可以复用。

以下示例对应 Chrome 本地预览测试。先准备 `task.json` 和 `values.json`，目标套接字需要提供同名控件和回执。测试脚本会自动创建整套环境。

```sh
cat > task.json <<'JSON'
{
  "goal": "Fill Title with exactly Morning 0, then Body with exactly Weather report 701, then press Preview once.",
  "allow": {"set_text":["Title","Body"],"invoke":["Preview"]},
  "expect": {"name":"Verified","role":"status"}
}
JSON
echo '{"Title":"Morning 0","Body":"Weather report 701"}' > values.json
pilot-agent task.json model.json --auto-skill preview.skill.json heading 'Private draft lab' values.json --write --socket /absolute/path/to/live.sock
```

下一次换内容时同步修改 `values.json` 和任务目标。参数名须与输入控件名一致，值须逐字出现在目标中，非空、无控制字符、最多 256 字符。也可分开调用，单独学习时由模型从任务和界面确定输入值。

```sh
pilot-agent task.json model.json --learn new.skill.json heading 'Private draft lab' --write --socket /absolute/path/to/live.sock
pilot-agent task.json --skill new.skill.json values.json --write --socket /absolute/path/to/live.sock
```

- 输出的 `skill_mode` 为 `learn` 或 `replay`。首次执行若 `ok=true` 但 `skill_saved=false`，说明任务已完成，检查 `skill_error`，避免重复提交。
- 支持窗口、单窗口邀请与本地套接字。最多 8 步，包括填写不同字段和可选的末尾一次按钮操作。单文件模式不支持整屏坐标和被动录制人工操作。
- 技能保存目标类型、页面标识、控件名和角色、操作顺序与预期回执。输入值、截图和运行时句柄不会作为参数保存在技能里。控件名本身可能包含敏感信息，请保管好技能、任务与参数文件。
- 调用方仍需确认目标设备、账号和操作授权。页面标识必须始终唯一，包括回执出现时。遇到标识变化、同一动作有多个同名候选、权限不足或回执异常会停止，已完成的步骤不会回滚。核对现场后可用新文件重新学习，程序不会自行切换模型重试。

### 复现学习测试

在有 Xvfb、D-Bus、GTK、AT-SPI、Chrome 和相应 Python 依赖的 Linux 环境运行。GTK 使用原生控件，Chrome 表单使用测试专用 DOM 适配器。另有 Chrome 画布测试，通过临时 CLI 适配器只提供 PNG 截图和鼠标输入。所有测试使用隔离窗口和合成数据。回放前移除模型配置，检查换内容、移位、控件角色变更、按钮变色、重复图案与页面标识变化。

```sh
scripts/test-agent-skills.sh       # 离线，首次使用预设动作
scripts/test-agent-skills.sh --bw  # 已配置 BW 隧道时，学习和修复使用真实模型
```

## 任务与模型配置

窗口任务示例见 [ticket.json](../pilot-agent/examples/ticket.json)。任务文件由操作人编写，`allow` 精确列出可操作的控件名。按名称和动作共同定位，候选必须唯一且可用。例如同名的搜索框和搜索按钮可分别用 `set_text` 和 `invoke` 定位。输入内容还必须来自目标文本或标签原文。回执用 `"expect":{"name":"Verified","role":"label"}`，可省略角色，重名时停止。整屏任务用 `"allow":{"click_rect":[左,上,宽,高]}` 和 `"expect":{"x":10,"y":20,"rgb":[0,255,0]}`，矩形按原截图整数像素定位，左上包含、右下不含。像素变化只能证明画面结果。已经满足预期时不派发输入。

- 离线模型配置示例为 `{"provider":"replay","actions":[{"op":"set_text","name":"Ticket number","value":"123456"},{"op":"invoke","name":"Verify"}]}`。示例编号要与测试标签对应。回放只用于执行器回归。
- [BW 配置](../pilot-agent/examples/bw.json)用 `curl` 请求本机回环的兼容接口，要求服务接受 JSON 输出、禁用思考选项和多模态消息。先自行建立可信的本地端口转发。仅本地地址不保证数据留在本机，转发目的地要由部署者确认。
- [流式配置](../pilot-agent/examples/stream.json)由外部调用方提供音视频时钟。每轮标准输出一行 `type=observation` 的 JSON，包含目标、允许列表、历史、当前控件和观察序号。使用 `--images` 时还包含 `png_base64`。在 12 秒内从标准输入返回一行 `{"turn":1,"action":{"op":"listen"}}` 继续观察，或用本轮序号和完整的动作建议。最终输出一行结果。流中有敏感内容，不要直接记录标准输出。音频由外部适配器传给模型，Rust 不采集麦克风。

默认只读，若尚未满足回执条件就返回 `read_only`。不开 `--images` 时只提供控件信息，控件名称也可能敏感。整屏任务必须启用图像。观察序号与原生帧凭据分离，模型不能提供原生 ID、命令行或邀请。每个填写目标最多写一次，调用按钮或点击后只轮询回执。连续不稳定只重试观察，写入失败不自动重放。超时或回执不明需人工复核。Ctrl+C 标记取消，返回调度器后丢弃旧建议，无法撤回已派发操作。当前没有高风险动作的逐次确认界面，仅在受控测试任务中使用。

## 复测

Linux 需要 Xvfb、D-Bus、xdotool、Python GTK/AT-SPI、Pillow 和项目已有的 live 依赖。使用隔离测试窗口，随机票号和独立提交日志。下列三种运行方式分别覆盖离线回放、BW 控件与附图推理、额外的真实 TLS 邀请。指定私网 IP 时会创建仅测试期间有效的测试窗口共享。

```sh
scripts/test-agent.sh
# 另一个终端运行 ssh -N -L 127.0.0.1:38103:127.0.0.1:8103 bw
scripts/test-agent.sh --bw
scripts/test-agent.sh --bw --tls PRIVATE_IPV4
```

2026-12-23，Linux 同机 Unix 套接字与同机 TLS 各完成回放、BW 控件及 BW 附图测试，六次均获正确票号且只提交一次。另由 Mac 客户端通过局域网连接 Linux 测试窗口，两种 BW 模式均取得唯一回执。Mac 本机桌面权限独立于此项测试。Windows 本机模拟表单和随机画布跑通过，但复测中曾出现重复回执、未收到回执及窗口不稳定，尚未通过发布验收。流式模型验证另见[音视频实验](omni-control.md)。

执行器对照数据与复现步骤见[执行层耗时复测](executor-latency.md)。

## 可选的流式表单模式

[Mac 实测和边界](mac-stream.md)。模型配置可使用 `{"provider":"stream_form","port":8103,"model":"coder390"}`，请求仅送到回环地址的 OpenAI 兼容流式服务。只支持控件任务。按顺序指定 allow.set_text 和 allow.invoke，二者均非空且总计最多八个动作。目标需明确写出各值与按钮。字段输入按完整 JSON 行执行，所有按钮须经完整流结束和列表核对才执行。中途失败可能已写入部分字段，不会撤销或重试。授权填写的字段本身也可能触发页面联动。

多按钮仅支持前一个按钮消失、下一个新出现且名称唯一的流程。最终回执提前出现、控件表在填表时改变、流被截断或提交不明确时停止。多按钮技能为版本 2，使用显式 --skill-staged 或下述常驻接口回放，普通 --skill 保留单提交限制。不要将按钮列表视为可以随意选择的候选集合。

### 自动选择学习或回放

本地窗口可以将受信任的目录绑定到常驻进程。按设备、应用和账号隔离目录，不要让外部输入决定目录或授权。启动命令示例为 `pilot-resident 8103 coder390 --write --skills ./my-skills`。每行发送一条 JSON，以下两条请求分别发给两个已打开且处于起始状态的窗口。

```json
{"op":"auto","window":123,"task":{"goal":"Set Topic to Coral. Use Review and continue to Completed.","allow":{"set_text":["Topic"],"invoke":["Finish","Review"]},"expect":{"name":"Completed","role":"label"}},"values":{"Topic":"Coral"},"role":"label","anchor":"Workspace"}
{"op":"auto","window":456,"task":{"goal":"Set Topic to Iris. Use Review and continue to Completed.","allow":{"set_text":["Topic"],"invoke":["Review","Finish"]},"expect":{"name":"Completed","role":"label"}},"values":{"Topic":"Iris"},"role":"label","anchor":"Workspace"}
```

- auto 可直接执行，也可提前 prepare 同一窗口。已准备的窗口号不一致时拒绝执行。缺少 --skills 或 --write 时不能执行自动写入。省略 role 和 anchor 时要求唯一 heading。
- 未命中时调用 discover，根据当前控件逐步操作。满足任务回执才保存。命中时从磁盘读取并核验权限、页面标识、字段和首个按钮。后续按钮在对应页面核验。无需传 skill 或指定 learn、replay。检查 skill_mode、skill_saved、skill_revision 和 requests。
- 可选 `"repair":true` 只在首个动作前检测到布局变化时重学。执行途中出错则停止，已写内容不会回滚。旧的手动接口、普通 --skill 的单阶段限制不变。CLI 的 --skills 与 --auto-skill 也支持多阶段回放。
- [Mac 记录](mac-auto.csv)覆盖六个已知 AppKit 表单。首次使用 coder390，随后重启进程并将模型端口置零，调换权限顺序、输入值和布局。两轮应用回调均为 6/6，回放共零次请求。prepared 为 1 时提前准备，0 时在 auto 内打开窗口。total_to_callback_ms 计入两种准备时间，截止最后一次正确点击，未含应用启动、寻找窗口、回执校验及保存。仅验证结构化窗口任务，调用方仍需提供任务、参数映射、授权和验收条件。

### 本地常驻进程

运行 `pilot-resident PORT MODEL --write`，使用受信任的本地管道，不监听网络。去掉 --write 则不能写入。每行一个请求和一个应答。手动模式每次先 prepare 并核对 ready，随后只能对同一窗口发送一次 learn 或 replay。再次 prepare 或 close 会释放旧会话，失败不会自动重试。手动模式不保存技能，调用者应先核验应用结果再保存返回的 skill。以下使用虚构窗口号。

```json
{"op":"prepare","window":123}
{"op":"learn","window":123,"task":{"goal":"Type Hazel into Search and press Search once.","allow":{"set_text":["Search"],"invoke":["Search"]},"expect":{"name":"Completed","role":"label"}},"role":"label","anchor":"Search"}
```

回放时重新 prepare，使用相同的 window 和 task，op 设为 replay，将 role 与 anchor 替换为返回的 skill 对象和 values 字段映射。

### 根据当前窗口选择动作

Mac 本地窗口可在 learn 请求里加入 `"discover":true`。也可以在 pilot-agent 的模型配置里指定 `{"provider":"discover","port":8103,"model":"coder390"}`。授权列表只规定可操作范围，顺序任意。无需设置 PILOT_FORM_STAGES。请只授权确实可以执行的按钮，模型可能选错。

```json
{"op":"prepare","window":123}
{"op":"learn","window":123,"discover":true,"task":{"goal":"Set Topic to Coral. Use Review and continue to Completed.","allow":{"set_text":["Topic"],"invoke":["Finish","Review"]},"expect":{"name":"Completed","role":"label"}},"role":"label","anchor":"Workspace"}
```

首次请求只提供当前可操作且已授权的控件名。输入值必须出现在目标文字里。模型每次只能选一个按钮，等待完整输出结束再点击。翻页后只允许选择新出现的按钮，不支持跨页填字段。最多执行八个动作。已写入的字段不会自动回滚。多按钮学习结果使用版本 3，回放仍须通过当前任务授权和窗口校验。详见[测试记录与限制](discovery.md)。

### 本地窗口的后台执行与人工接管

macOS 和 Windows 在 `pilot-resident PORT MODEL --write --skills DIR --background` 或 `pilot-agent TASK MODEL --skills DIR VALUES --write --background --window XID` 中只对可见的后台窗口使用辅助功能接口。只写空字段，不主动聚焦，不降级到键鼠。应用自身仍可能弹窗或激活，此时后续操作会停下。目标应用已经在前台时也会拒绝。macOS 要求目标提供可操作的 AX 控件。Windows 通过 UI Automation 确认目标，在写入前复核原生子窗口、父子关系和进程。目前后台操作只支持标准 Edit、Button 和对应的 WinForms 控件，不支持任意自绘控件。其他平台暂不支持这个标志。

Mac 前台本地 AX 控制会话从首次观察起比较 HID 输入计数和焦点。移动鼠标、键盘输入或丢失目标焦点可触发 `user_takeover`。不采集按键内容。检查发生在观察和写入边界，无法撤回已经发出的动作，模型正在生成时可能要等返回才能看到错误。后台模式允许用户在其他应用继续操作。

Windows 前台控件会话检查前台窗口和系统最近输入时间。检测到用户接管后，本会话停止，重新启动前应检查实际结果。这个保护用于本机控件会话，不改变远程桌面的输入方式。

### 本机助手

Windows 和 macOS 在未连接时可从主页右下角打开本机助手。选择窗口后输入或通过系统听写录入指令，再预览确认。确认后有 3 秒取消时间，随后执行。可按 Esc、点击停止，或在停止输入框听写“停止”。需要自行启用系统听写，助手不监听麦克风。正在执行的动作可能已经生效，停止不会回滚。

macOS 默认 Chrome 可能只允许填写，按钮没有提供 AXPress。可在助手中选择“打开独立 Chrome”，在新窗口打开页面，再返回助手刷新。该入口启用完整辅助功能树，浏览器配置保存在 `~/Library/Application Support/DesktopPilot/AssistantChrome`，使用独立的登录状态。网页控件名以辅助功能树为准。

CLI 用 `pilot-cli --local list_windows` 获取可用窗口。以下 JSON 为 `pilot-agent --assist` 的标准输入，替换窗口编号和控件名后使用。

```json
{"window":123,"text":"把城市填成深圳，然后点击预览"}
```

预览只读。核对返回的窗口和动作后，将响应中的 `preview` 字符串加入原请求并交给 `pilot-agent --assist --write`。执行前重新核对窗口、动作、控件角色和位置。摘要用于发现变化，不是一次性凭据。只收到动作确认时仍需检查业务结果，不能在超时后自动重发。

指令由本地规则解析，不调用模型。支持“把城市填成深圳”“在城市输入深圳”“填写城市=深圳”等写法，用“，然后”串联，最多四步。只允许最后一步点击预览、搜索、查找等限定按钮，不支持发送、发布。不得在指令里输入凭据。预览会显示填写内容。测试程序见 [本机助手集成测试](../tests/local-assistant/README.md)。

### 有限续跑和重复请求

- 对技能库的 auto 请求加上 `"request_id":"job-20261224-001"`，CLI 对应 `--request-id job-20261224-001`。8 到 128 个 ASCII 字母、数字、下划线或连字符。首次写入派发前在库的 .requests 下独占创建哈希标记。观察、锚点校验或模型请求在任何写入前失败时可用原 ID 重试。默认在标记创建后同键返回 duplicate_request，原操作可能只做了一半，请检查应用。进程重启后也生效。标记不会自动过期，不代表原操作成功，发生中断后先核对实际状态。未指定键时没有跨请求去重。
- macOS 本地窗口的已学技能可以显式启用 [中断后核对并恢复字段](field-recovery.md)。用 `pilot-agent --skills DIR --request-status ID` 查询检查点。
- 版本 3 技能在回放时可加 `"resume":{"Review":["Preview"]}`，CLI 用 `--resume aliases.json` 传右侧对象。原名和别名都须已在学习和回放时的 invoke 授权集合内。只允许在前一个按钮已经成功返回且消失、原目标缺失时，替换一次非最终的中间按钮。要求新按钮连续可见、名称唯一、角色相同，再次观察后才执行。单个别名走本地规则，多个获准别名时仅将可见候选交给规划器选择。不会回放已完成动作或覆盖原技能。不能用来更换最后提交按钮。已发出的请求回执不明时仍须人工核对。
- 表单 SSE 可选扩展为每个 JSON 块附带从 0 开始的 sequence_number。相同序号和内容的块只处理一次，允许提前最多 32 块，最多 4096 块。序号冲突或结束时有缺口会阻止提交。普通未编号流保持原协议，共用的响应 id 不作为块序号。不自动重连，已填写的字段不会回滚。

[2026-12-24 原生对照与接管测试](freefall-2026-12-24.md)

## 远端单次查窗

在 `pilot-cli --password-stdin session` 中通过标准输入完成登录后，发送一行 `{"op":"inspect_window","title":"City form QA"}`。它依次列出授权窗口、选择标题完全匹配的唯一窗口、获取一次性控件帧。不会激活窗口或发送键鼠事件。客户端会改变当前采集目标，调用前的帧立即失效。失败后请重新检查目标。重名返回 `ambiguous_window`，没有匹配返回 `window_not_found`。局域网主机会核对真实进程与标题，返回的编号只在本次列表内有效。

需要共享方已开放普通用户桌面的结构化窗口能力。SYSTEM 画面共享不提供此接口。查看权限不会因此获得写权限。117 上的普通用户常驻共享已用只读测试窗口验证。

## 在 macOS 上复用控件执行进程

用于受信任的本地调度程序。单个进程串行处理多个原生窗口任务，每次只绑定一个窗口。仅在调度程序已经获准访问这些窗口时使用。不要把标准输入直接连给模型或网络客户端。网页、远程连接、图像操作、普通单窗口 session 和 pilot-resident 仍使用原来的入口。

```sh
# 使用含此功能的新版 CLI 与配套 Swift 宿主
pilot-cli --local native-pool --write session
```

省略 --write 时仅允许观察。--local 需要启动它的终端已有辅助功能和录屏权限。使用打包的新版本时可用 --app 代替 --local 来复用后台 App 进程。旧安装包不支持这个命令。不会因某一路启动失败就自动换路。启动后每行输入一条 JSON，每行返回一个结果。

1. 可选发送 `{"op":"ready"}` 预热并检查权限。计费或计时时应单列首次启动。
2. 在单独的进程里通过 `pilot-cli --local list_windows` 查出本次目标，核对实际的进程、编号和标题。向常驻进程发送 `{"op":"route","xid":42,"pid":123,"title":"My Form"}`，把示例值替换为真实目标。只接受非空标题和普通原生窗口。核对返回的进程启动时间及应用身份，确认当前业务记录和账号再授权操作。
3. 发送 `{"op":"observe","controls_only":true}`。检查控件和业务条件后，在本帧范围内使用 set_text 或 invoke。每次操作都需要新的 frame 和控件 id。禁止将上一个任务的控件列表复用于新任务。
4. 发送 `{"op":"handoff"}` 并等待 released 为 true。此操作会移除当前目标、控件凭证与输入状态。下个任务重新 route。结束整个进程时单独输入一行 quit。

目标变化或者操作失败时停止。仅当观察报 unstable_window 时才可在同一任务里有限重读。写入后连接断开或回执不确定时先核对实际结果，不重发。进程复用不提供跨任务的去重，业务方应独立管理请求编号。

默认使用 AXPress。仅对已检查过的应用可在 --local 启动前显式设置 PILOT_AX_BUTTON_BUNDLE 为单个 bundle ID。此实验选项要求独立的发送输入事件权限，仅适合聚焦后能用空格激活、激活后按钮会消失的标准前台按钮。键盘焦点切换存在竞态，不适合敏感、不可撤销或有并发人工输入的任务。投递后不自动补按。--app 会清除该实验选项。

### 按名称执行一个已知步骤

新版 macOS native-pool 在 --write 模式下支持 perform_named。先按上面的 route 核对窗口和应用身份。只对已经批准、控件名称唯一且已知下一步的操作使用。以下两行分别填写空字段和点击按钮，按实际授权逐条发送，每步等待上一步返回。

```jsonl
{"op":"perform_named","action":"set_text","name":"City","value":"Rome"}
{"op":"perform_named","action":"invoke","name":"Preview"}
```

- 每次请求都重新获取两份一致的控件快照，按完整名称和动作匹配。名称最多 255 个 Unicode 标量，文本值最多 256 个，不能为空或包含控制字符。查找和写入在同一次本地调用内完成，共用该次请求的录屏权限检查。写入前仍复核焦点、目标、控件和人工接管状态。即使未找到控件，先前暴露给调用方的 frame 也不能继续使用。
- control_not_ready 表示没有可执行的匹配，unstable_window 表示观察不稳定。只有这两种观察结果允许短暂等待再有限重查。ambiguous_control 表示存在多个匹配，停止并核对目标。其他错误、断线和超时均不自动重发，旧版本报错时也不自动换另一条路径执行。
- ok 仅表示该步操作返回成功。完成后再 observe 检查业务回执，最后 handoff。如果需要核对记录、依据画面决定下一步或控制指定控件实例，应使用显式 observe 和带 frame 的操作。

### 连续按钮的前台加速

已知下一步按钮名称且每步都会移除旧按钮时，可在独立本地进程中对一个事先验证过的应用启用。不要把这个开关设成全局环境变量。先确认没有并发人工操作，且辅助功能、录屏和发送输入事件权限已就绪。

```sh
PILOT_AX_BUTTON_BUNDLE="$VERIFIED_BUNDLE_ID" pilot-cli --local native-pool --write session
```

完成 route 和业务核对后逐条调用 perform_named。每次都等当前步骤的响应，看到错误时按上一节的规则处理。成功 invoke 的 via 字段为 focused_key 或 ax_press。前者要求前台原生窗口中的直接子按钮、可设焦点、匹配已批准应用且具备发送权限。发送前再次核对焦点，发送后等待旧控件退出，最多等 300 毫秒。旧控件退出不能证明下一步正确完成，仍需核对最终回执。按键投递后不会补发 AXPress。

如果下一步尚未出现，执行器会短暂观察窗口子控件数量，变化时提前结束等待，随后再做完整双快照。子控件数量只用于唤醒，不能决定要按哪个按钮。对会保留旧按钮、同名按钮重复、焦点不稳定或有不可撤销操作的场景，请使用默认路径。

### macOS 前台原生控件的选中状态回执

本地测试构建支持在启动 `pilot-cli --local native-pool --write session` 前同时指定
`PILOT_AX_BUTTON_BUNDLE`（单个已验证的 bundle ID）与 `PILOT_AX_TOGGLE_KEYS=1`。
默认关闭。前者也会启用已有的原生按钮按键路径，建议为指定应用单独启动进程。
仅在 `perform_named` 的 invoke 中尝试这条切换路径。目标须为支持设置焦点的原生
AXRadioButton 或 AXCheckBox，选中状态可读，前台应用与配置匹配，且允许投递事件。
操作语义是触发一次切换。若要设置为指定状态，调用方应先核对当前状态，避免重复触发。

发键前重新核对窗口、控件、原状态和焦点。向目标进程发送空格后，等待原控件状态反转，
并再次校验窗口、控件及状态。成功返回 `via=toggle_key`。轮询期限 300 毫秒，
单次系统调用可能使总时间更长。结果不明时返回 `outcome_unknown`，不得自动补按。
焦点检查和异步事件处理之间仍可能发生焦点转移。只用于已测试的前台操作，
勿用于用户同时打字或重要提交。选中状态回执不能证明业务提交成功。

### 只查找原生窗口的工具栏

启动独立的本地 native-pool 进程时，可设置 `PILOT_AX_TOOLBAR_BUNDLE` 为已核对的单个应用 bundle ID。
仅影响 `perform_named`。例如在访达的独立测试窗口中指定 `com.apple.finder` 后，
查找范围为窗口直属的唯一 AXToolbar 及其子树。每次遍历重新定位工具栏，检查所属窗口。
应用不匹配、工具栏缺失或不唯一时拒绝操作，不会扩大范围到文档与侧栏。
普通 observe 仍读取完整窗口，仍可能达到树大小上限。只在明确知道目标属于工具栏时使用。

### 原生窗口内连续按键与标签确认

同一 macOS native-pool 写会话中，若上次 `perform_named` 的 invoke
使用 `ax_press`，并且它改变了一个长期存在的公开静态文本，可将预期的新文本
作为下一次 invoke 的 `after_label`。例如在已授权的计算器测试窗口中：

```jsonl
{"op":"perform_named","action":"invoke","name":"1"}
{"op":"perform_named","action":"invoke","name":"2","after_label":"\u200e1"}
{"op":"perform_named","action":"invoke","name":"删除","after_label":"\u200e12"}
{"op":"perform_named","action":"invoke","name":"删除","after_label":"\u200e1"}
```

每次都等待上一步成功并核实状态。此处 U+200E 来源于测试机的 AXValue。
标签必须属于原窗口，在上次动作前不存在同值，当前唯一，并保有同一控件引用。
收到下一步时重新观察，检查两秒有效期并读回原始值。检查通过才允许旧按钮仍在或同名按钮再次出现。
总计仍限八次 invoke，handoff 结束会话。receipt_mismatch 表示本次没有发出动作，
调用方应检查实际界面。不要去掉条件重发。该条件适用于已知、可逆的低风险操作，
不能把时钟变化等无关标签当作业务成功凭证，也不能保证不可撤销操作恰好提交一次。

显式工具栏模式还支持单窗口非文档应用的 AX 副标题。完整 AX 标题在绑定时固定，
窗口服务器的主标题必须完全相符。副标题路径禁用整窗快照，标题改变时重新核对目标。

### after_label 的增量校验

本地原生命名操作在提交按钮后短暂保留该次的控件状态，用于核对下一条带
`after_label` 的 invoke。每一步重新读取完整窗口控件树。只有窗口、控件身份、
次序及其他属性保持一致，且唯一变化为预期静态标签的文字与可选的位置尺寸变化，
才省去第二轮完整遍历。动作列表按当前目标名称查询，因此单独核对当前按钮的动作、
控件引用和可用状态。写入前仍校验标签原值的变化、新值、目标窗口、输入接管和单次租约。

首次操作、工具栏限定、未声明回执的操作或布局变化继续使用双快照。
同名目标不唯一、回执错误、标签被替换或过期时不会凭旧控件继续。
该机制不会主动补发，调用方必须验证最后一步实际结果。

## Windows 远程单窗口的纯控件模式

适用于能完整暴露 UI Automation 控件、状态和业务回执的独立窗口。默认仍会截图，即使客户端只请求控件。若表单有只在图像中显示的金额、提示、遮罩或自绘校验信息，应保留默认模式。

在共享端启动前，用 PowerShell 为当前进程及其子进程设置 `$env:PILOT_UIA_REMOTE_CONTROLS = '1'`，再启动新版宿主并共享单个窗口。重启宿主前移除该变量即可恢复默认行为。客户端继续使用 `controls_only: true` 请求。宿主的原始响应会带有 `"validation":"uia"`。整桌面、系统服务的屏幕通道、引导控制、普通图像请求和本地执行器不通过这个开关切换。

每次读取创建一份新控件树。动作执行前再次读取并比对整个窗口和控件树，再核对目标和祖先，仍要求一次性 frame、写权限和有效期。读取期间不做第二份快照，也不比较像素，因而无法发现仅画面变化或控件树未体现的业务变化。任务必须独立核对完成条件。写入结果不确定时不要自动重试。

### 单层 Windows 表单加速（实验）

仅在已确认表单结构的情况下，同时设置 `$env:PILOT_UIA_REMOTE_CONTROLS = '1'` 和 `$env:PILOT_UIA_FLAT_FORMS = '1'` 后启动宿主。只适用于单窗口纯控件模式。此路径枚举同进程、同线程、可见的直接子窗口，支持标准 Win32 和 WinForms 的静态文字、普通编辑框和按钮。静态文字经 MSAA 复核角色及保护状态后只读名称，编辑框和按钮仍逐个通过 UIA 读取并在写入前重新校验。嵌套、隐藏、密码、只读编辑框或不受支持的子窗口会令任务停止。移除第二个变量并重启即可恢复通常的 UIA 遍历。

此模式无法发现没有独立 HWND 的虚拟控件。浏览器、自绘界面、有浮层或依赖像素判断的任务应保留默认模式。出现错误时不会自行切换路径重新提交。

### 分段测量

可选设置 `$env:PILOT_UIA_TRACE = "$env:TEMP\\dp-uia.jsonl"`，实际路径需为绝对路径。只在短时测试中开启，文件以追加方式记录，需自行清理。每行对应一次宿主处理，`read` 区分观察和动作，耗时单位为微秒。各阶段按顺序计时，不含网络、模型、首次创建 UIA 对象或写日志时间。

| 字段 | 范围 |
| --- | --- |
| tree1 / tree2 | 窗口身份检查与控件扫描，第二次出现在像素路径 |
| capture / caret | 初次截图、光标等待及重采样 |
| core | 构造请求和执行核心校验 |
| check / act | 写入前窗口检查、目标复核和动作调用 |

缺少某阶段可能是该路径跳过此步骤或提前失败。日志没有窗口标题、控件名、字段值和令牌，成功与否需结合任务报告和应用回执确认。
