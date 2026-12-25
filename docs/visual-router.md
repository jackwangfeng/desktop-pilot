# 切换实时视觉模型

开发版入口为 `python3 -m scripts.vision.router`。Rust 的 `vision_stream` 负责目标标签检查、授权、派发前刷新、回执和技能管理。Python 负责与模型通信。模型配置分为两项，替换时不用改执行器或迁移已有技能。

选择器会在当前候选动作旁附上可用的控件边框，按窗口宽高分别换算到 0–1000。BW 提示超过 512 字符时省略边框。区域或字段状态变化会使上次答案缓存失效。`fused_frames` 统计构造了带位置提示的帧数，包含可能在派发前作废的帧。

| 配置 | 可用实现 | 职责 |
|---|---|---|
| `trigger` | `gpt_live`、`bw`、`immediate` | GPT-Live 接收 WebRTC 视频，BW 对变化的图片进行连续判断，immediate 直接进入动作选择 |
| `selector` | `decisions`、`bw`、`bound` | 根据新截图和已确认动作，在有限候选中选择下一步或停止 |

[OpenAI 示例](../pilot-agent/examples/visual-live.json) 使用 GPT-Live 1.2 和 GPT-6 Luna。[BW 示例](../pilot-agent/examples/visual-bw.json) 使用 MiniCPM-o。两项可独立替换。BW 模型名可选 mini 或 joy，OpenAI 的模型 ID 必须支持对应的接口。更换配置后在下一次任务生效。不会在模型失败时擅自改用别的服务。

## 自动选择与固定流程

[自动配置](../pilot-agent/examples/visual-auto.json) 适用于单窗口。用 `routing` 代替手动指定的 `trigger` 和 `selector`。启动时根据授权动作数、固定表单声明和云端许可选定路线，执行期间不切换。配置不能同时指定两套策略。跨窗口批次继续使用显式配置。

| 条件 | 行为 |
|---|---|
| 启用技能库且已有匹配技能 | Rust 核对后直接回放，跳过模型和视频触发 |
| `fixed_form=true`，恰好一个字段和一个按钮 | 默认直接执行固定流程，前提是调用方已确认无额外条件 |
| 其他任务 | 默认由 BW 负责观察和选择，可用 `bw_model` 选择 mini 或 joy |
| `allow_cloud=true` 且授权动作总数大于 2 | GPT-Live 判断就绪，Decisions 选择动作 |
| `live_gate=true` | 必须显式允许云端。使用 GPT-Live 判断就绪，固定单字段流程省去 Decisions |

`allow_cloud=false` 仅禁止自动路由使用 OpenAI，BW 仍会收到画面。可在 routing 中设置 `live_model` 和 `decisions_model`。报告里的 trigger 和 selector 是计划配置，used 记录技能、固定动作或选择器路径。requests 只统计选择器调用，视频会话和委派另计。

[直接执行](../pilot-agent/examples/visual-fixed.json) 不会解释 condition 里的自然语言。需要先观察画面时选[视频委派](../pilot-agent/examples/visual-live-bound.json)。[客户端委派](https://developers.openai.com/api/training/gpt-live/7-client-delegation)只提供就绪信号。bound 从授权表和 values 取唯一动作，连续两次观察的像素、控件和历史一致后才提议写入，先填字段再点按钮。bound_proposals 统计提议次数，成功以应用回执为准。涉及条件分支、动态收件人或必须逐次视频确认时，请关闭 fixed_form 并省略技能参数。

## 运行

已在 Linux、Python 3.12、Chrome、Pillow、websocket-client、httpx 上测试。先运行下列构建，再按所选模型准备环境。

```sh
cargo build --locked --release -p pilot-agent -p pilot-web --bin pilot-agent --bin pilot-cli
python3 -m scripts.vision.router --help
```

- OpenAI 从当前工作目录已忽略的 `.env` 读取唯一项目密钥。GPT-Live 使用独立的临时浏览器配置，可用 PILOT_CHROME 指定 Chrome 程序路径。音轨为零采样，无需麦克风。会话按使用计费。第 12 次观察如果还没有委派，会补一次检查提示。委派允许进入下一步判断，重复委派不会直接导致写入。
- BW 采用 SSH 别名 bw，事先用 `bash scripts/vision/connect.sh mini` 或 `joy` 启动对应的私有服务。BW 不需要 OpenAI 密钥。单次问题上限 512 个字符。
- 只对明确授权的测试窗口使用。选择的服务会收到窗口画面和判断条件。选择器还会收到目标、候选值和已执行的动作。不要用真实收件人或含敏感信息的窗口测试。

下面的示例适用于已授权的离线表单，标签为 Pilot Test、字段为 Draft、按钮为 Send，成功后出现 Confirmed。PILOT_SOCKET 指向窗口宿主的私有 socket，也可换成 `--window 窗口ID`。

```sh
printf '%s\n' '{"goal":"Fill Draft with Hello then press Send once.","allow":{"set_text":["Draft"],"invoke":["Send"]},"expect":{"name":"Confirmed","role":"label"}}' > task.json
printf '%s\n' '{"Draft":"Hello"}' > values.json
python3 -m scripts.vision.router task.json pilot-agent/examples/visual-live.json \
  --values values.json --memory ./history --skills ./skills --request-id demo-001 \
  --write --socket "$PILOT_SOCKET"
```

首次通过回执后保存操作顺序。下次把目标和 values 中的 Hello 同时换成新值，使用新的业务请求 ID。已知同一请求重试须保持原 ID。技能命中时直接回放，不打开模型会话，也不重新评估自然语言条件。只有固定、无分支、每次都应填写的表单才能明确设置 `fixed_form: true` 并启用 `--skills`。每个应用和业务条件使用独立的技能目录，精确标签不能证明应用或收件人身份。条件可能改变时省略 `--skills` 和 `--request-id`，每次都重新判断。

目前最多两个必填字段和六个授权按钮，每一步最多两个可用候选，学习模式只允许一个终止按钮。暂不支持在这个入口任意生成文本或坐标。遇到结构变化默认拒绝，显式 `--repair` 才能在首次写入前重学，终止按钮名必须保持一致。中途失败先检查应用状态，不要自动用新 ID 重试。

## 跨模型验收

下面的测试使用隔离的 Xvfb、GTK、AT-SPI 和 xdotool，仅写入临时文件。第一份配置负责初学，第二份负责换值回放和修复。最后切回第一份配置验证修复后的技能。每次重新启动 agent。此命令使用付费 OpenAI 接口。

```sh
PYTHONPATH="$PWD/scripts" xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
  dbus-run-session -- /usr/bin/python3 -B pilot-agent/tests/visual_route.py \
  pilot-agent/examples/visual-live.json pilot-agent/examples/visual-bw.json
```

[逐例记录](visual-route.jsonl)包含两次开发阶段的失败和最后一轮七项检查。第一次未收到委派并达到步数上限，第二次选择器在填入后停止。随后增加静态画面的重复采样、一次检查提示、原尺寸决策图片和逐项动作说明。最后一轮 GPT-Live 触发后由 Decisions 做了两次选择，学习耗时 7600 ms。换配置、换值和移动控件后的回放为 461 ms。按钮变为复选框时先拒绝，显式授权修复后由 BW 用 668 ms 完成。再切回 OpenAI 配置的回放为 181 ms。两次回放都没有模型请求。错误标题和重复 ID 也都没有写入。时间取 agent 的 elapsed_ms，排除启动外层 Python 和关闭会话。单一测试应用各一次，不代表其他任务或平台的性能。

## 在同一工作流里复用视频会话

对于同一用户、同一应用和同一判断条件下的多个独立窗口，可显式指定后续任务。每个窗口必须提前获得授权，不能把不同用户、租户或敏感程度不同的任务放在一起。视频模型可以看到同一批次的前序画面。默认单任务仍在结束时关闭连接。

```sh
python3 -m scripts.vision.router task1.json pilot-agent/examples/visual-live.json \
  --values values1.json --write --window 123 \
  --next-window 456 task2.json values2.json
```

仅支持 GPT-Live 加 Decisions 和不同的窗口 ID。每批最多 8 个窗口，批次启动 120 秒后拒绝开始新任务。复用视频连接和 HTTP 客户端，每个窗口启动新执行器，重新等待委派、检查授权、核对回执。新窗口开始时记录已有委派数量，只有计数增加才允许选择器判断，新委派本身不会下发动作。批次遇错停止，不自动重试业务。批量入口不支持技能学习或回放。远端执行器可通过 Python 的 `live_batch` 接入已经授权的双向 JSONL 流，调用方负责限制窗口与用户范围并关闭通道。

每个动作只向模型提供当前可用且授权的候选。上一按钮消失且出现新授权按钮后才继续。最多缓存当前一步的四种完全相同的截图判断，控件、尺寸、目标、候选或已完成动作变化时清空。执行端仍核对最新画面。每个任务最多 40 秒的路由处理预算，在收到观察时检查。选择请求按每个授权动作 4 次分配，至少 8 次，Decisions 上限 12 次，BW 上限 20 次。达到上限返回 `visual_budget_exceeded`，此时目标应用可能已有部分改动。
