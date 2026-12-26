# 同一模型看屏与决策

`pilot-agent` 的实验性 `live_vision` 接口使用一个常驻视觉模型。BW 上实测了 MiniCPM-o 4.5。屏幕按需取样，每个任务独占一个连接。模型把多张 PNG 编码到同一段视觉上下文中，直接生成一次填入、按键、坐标点击、等待或停止。它收到目标、授权范围和已确认的动作历史。宿主提供位置时，还会附上最多 12 个名称唯一、已授权且可操作的控件提示，包含操作、名称、窗口内归一化边框及可用的字段状态。边框按左、上、右、下排列，范围为 0–1000。提示里不附字段原文，截图本身仍可能包含敏感内容。没有额外的 OCR 或第二个模型，也不需要麦克风。

这个版本每次只处理一项推理。Rust 在推理期间抽查画面，派发前再取一帧，比对像素文件、控件和宿主绑定。旧决定会作废，完整读回的视觉缓存可以留给下一帧。连续六次变化会停止任务。等待时画面没有变化就不再请求模型，两秒后超时。GPU 最多累计 12 帧后重建缓存。任务结束会关闭会话。持续动画、光标闪烁和高速视频仍有局限，模型不会看见采样间隔内的全部变化。

## 运行方法

需要已有的 BW 模型目录、Python 环境、SSH 别名和空闲的 GPU 0。把同版本的 `worker.py` 和 `start.sh` 放在 BW 的 `~/desktop-pilot-live/` 下。旧的 worker 进程不会热加载新协议。模型端使用私有 Unix socket。以下命令只在本地回环地址转发，建议使用独占的受信任机器。转发端口没有额外鉴权，其他本地用户也可能连接。

```sh
cargo build --locked --release -p pilot-web -p pilot-agent --bin pilot-agent --bin pilot-cli
bash scripts/vision/connect.sh miniact
remote_home=$(ssh bw 'printf %s "$HOME"')
ssh -NT -o ExitOnForwardFailure=yes -L "127.0.0.1:39157:$remote_home/desktop-pilot-live/miniact.sock" bw
```

另开终端，用授权的测试窗口运行。截图和任务内容会传到 BW。请先使用隔离窗口和测试数据。

```sh
target/release/pilot-agent pilot-agent/examples/ticket.json pilot-agent/examples/live-vision.json \
  --images --write --socket "$PILOT_SOCKET"
```

当前帧上限为 1024×768，含 base64 的一行请求最多 2 MiB。只允许任务授权的控件或桌面矩形。主机校验文本来源、控件是否可用和操作回执。控制台报告包含帧数、复用帧数、决策次数及模型预填充、解码累计时间。两项模型时间和本地检查可能重叠。

### 精确标签约束

在模型配置中可增加 `"required_label":"Pilot Test"`。每次调用模型前，当前控件树必须有且仅有一个同名、可用的 label。缺少、重名、禁用或仅部分匹配时返回 `vision_label_mismatch`。只看图片的目标无法满足此约束。配置仅适用于当前模型决策路径，不会随技能回放自动继承。

标签可能出现在聊天正文或其他位置，不能作为收件人身份凭证。只用自然语言要求模型检查对象存在误发风险。涉及外部发送或不可逆操作时应独立校验业务目标并确认。测试中的聊天程序仅写临时文件。

## 可复现实验

Linux 需要 Xvfb、xdotool、AT-SPI、GTK 3、Python GI 和 Pillow。隔离桌面的测试程序会在本地创建真实窗口。测试控制器只向回环端口转发数据，收到第一帧后可以触发换色或隐藏颜色。每例重启客户端，交替运行滚动缓存和 `latest_only: true` 单帧对照。随机票号每次重新生成。

```sh
PYTHONPATH="$PWD/scripts" xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
  dbus-run-session -- /usr/bin/python3 -B pilot-agent/tests/live_vision.py 39157
```

测试包含失败样本，任一失败都会以非零退出。可在端口后指定用例名，例如 `ticket_blank green_A_move red_B_memory guard_chat_wrong`。回执以应用文件为准，填过的字段再次写入也判失败。记忆题在第一帧后将两按钮变灰，测试另取两个按钮内部像素验证最后一帧确实已经变灰。

另有固定选项基线 `pilot-agent/tests/live_choice.py mini`，使用旧的 `mini` 观察服务，在同样的隔离环境执行。它把字母映射为预设动作，不能用来评价自由生成动作的成功率。

## 0.18 融合实测（2026-12-24）

Linux AT-SPI 单窗口可写 socket 可用 `--field-checks FILE` 加载本机规则，例如 `{"Draft":"Hello"}` 或 `{"Ticket number":{"digits_from_label":6}}`。后者要求唯一的六位 ASCII 数字标签。宿主检查待填值和空白状态，按按钮前重新核对字段。模型只收到字段是否为空、是否匹配的状态提示。已占用且无法证明内容正确时会停止。规则由调用方配置。涉及特定会话的任务还应设置 `required_label` 并独立核对目标身份。

[40 条逐例数据](fusion-2026-12-24.jsonl)使用 BW MiniCPM-o 4.5 和隔离的 Linux GTK 窗口。两组都开启控件融合，表单与聊天使用宿主字段校验。每个条件各跑一次，正确拒绝也计通过。

|场景|滚动视觉缓存|单帧|
|---|---:|---:|
|当前颜色与颜色对调|8/8|8/8|
|变灰后回忆先前颜色|4/4|2/4|
|票号与草稿，含正确预填和冲突拒绝|5/5|5/5|
|相似错误标题，未约束目标|0/1|0/1|
|精确标签约束，正确和错误标题|2/2|2/2|
|合计|19/20|17/20|

两次未约束的错误标题测试均误按了离线发送按钮。精确标签约束在模型调用前拦截了错误窗口。字段匹配不能证明收件人正确。两组通过数的差距全部来自颜色记忆题。这组实验无法单独衡量控件提示的收益，也没有测真实聊天或竞品。

## 早期纯图片 BW 实测记录

[38 条逐例数据](live-vision.jsonl)来自 Linux Xvfb、真实 GTK 应用和 BW MiniCPM-o 4.5。每种模式各跑 19 个场景，每格中的每个具体场景仅一次。计时从启动 agent 到退出，包括 SSH 转发、观察、模型和回执，排除模型加载、启动 GTK 与创建转发。下表耗时为各组成功样本的中位数，含失败的组只列通过数。

|场景|滚动视觉缓存|单帧|
|---|---:|---:|
|按当前颜色选择按钮|4/4，378 ms|4/4，411 ms|
|推理时红绿对调|4/4，750 ms|4/4，751 ms|
|按钮变灰后按先前颜色选择|4/4，768 ms|0/4|
|读取随机票号填空并确认|1/1，1205 ms|1/1，1240 ms|
|离线草稿为空|1/1，818 ms|1/1，878 ms|
|已有正确票号或草稿，应直接提交|0/2|0/2|
|相似错误标题，仅靠模型停止|0/1|0/1|
|额外精确标签约束，正确标题和相似错误标题|2/2|2/2|
|合计|16/19|12/19|

单帧模式在变灰后四次都选择等待，超时退出。滚动模式保留了之前的颜色。这四例解释了全部通过数差距。两种模式都重复填写已有正确值，并在没有标签约束时误按了离线窗口中的发送按钮。增加约束后错误窗口零模型请求、零写入。这里仅验证了选定场景，任务数量、独立应用和重复次数不足以证明普遍速度优势。没有测试真实聊天发送、其他平台或与第三方软件的竞争结果。

本轮 agent SHA256 见逐例数据，BW worker SHA256 为 `3fb33cff20e42a34c9f92cb8a9589b30089acd1e3d9b66007ddac109e1b4783a`。

## OpenAI 无语音实验

[逐例记录](openai-visual-decisions.jsonl)分两条独立路径。两者使用项目 API Key，运行会产生费用。从仓库根目录启动，密钥由 Python 从当前目录已忽略的 `.env` 读取，不进入浏览器、提示或结果。请仅使用隔离环境。

### GPT-Live 视频触发

依赖 Chrome 和 Python websocket-client。[WebRTC 会话](https://developers.openai.com/api/docs/guides/voice-webrtc?api=live)使用浏览器合成色块视频，音轨持续发送零采样，不开麦克风。任务开始时用文字要求绿色触发一次客户端委派，红色等待。默认不追加任何提示。`--prompt` 在第 40 帧补一次文字提醒，单独统计。

```sh
python3 scripts/vision/gpt_live_probe.py --connect --onset 24
python3 scripts/vision/gpt_live_probe.py --connect --red-only
```

最初两次追加提示的实验出现上下文注入未完成错误，保留在记录中。之后同时改了静音时钟、会话长度和提示，不能确定单一原因。有效会话记录了静音包数和视频接收报告。按画布帧编号差乘 125 ms 估算响应间隔，精度受浏览器调度影响。客户端仅统计委派事件，没有连接写入工具。[客户端委派事件](https://developers.openai.com/api/docs/guides/live-delegation?delegation-mode=client)本身不含具体操作参数。

无追加提示时，三次在约 2、3、6 秒变绿，分别在变色约 1.00、1.38、0.75 秒后收到一次委派。两次全红都没有委派。另四次使用追加文字提示，两次变绿与两次全红均符合预期。样本只验证二元触发。

### 中文登录页倒计时测试

在 Linux 仓库根目录使用项目的 `.env`、Chrome、websocket-client、Pillow 和系统字体 fonts-noto-cjk。每个参数都会单独启动一次计费会话。只发送合成画面和静音音轨，不读取真实桌面或发送短信。

```sh
python3 -B scripts/vision/live_login_probe.py --connect sent error idle sent
```

复用视觉路由的 `video_gate`，让 `gpt-live-1.2` 只在验证码按钮变为重发倒计时时通知客户端。各组初始画面都有“验证码”，随后焦点改变并输入掩码。第 12 帧沿用路由的通用提醒。sent 和 error 从第 24 帧显示“发送中”，第 32 帧分别出现倒计时或失败提示。idle 停在输入后。提前触发、漏报、误报、缺少视频编码或接收报告、未确认关闭均不能通过测试。

一次四会话复测中，建连用时 1.77–2.41 秒。两次 sent 从提交倒计时首帧到本地轮询发现委派分别为 1642、1138 毫秒，包含采样等待。error 和 idle 各观察 80 帧，均未触发。四次均收到 WebRTC 视频接收报告。该结果只覆盖一种布局和指定条件。委派仅用于提醒执行器重新检查状态，不能证明短信送达或登录完成。

### Decisions 选动作

使用 [Decisions API](https://developers.openai.com/api/docs/guides/decisions) 和 `gpt-6-luna`。测试需要上文的 Linux 环境及 Python httpx。只上传隔离 GTK 窗口缩略图和题目。每次选一个固定选项，Rust 执行器在授权内执行。等待回答期间持续观察，返回后再次核对。过期答案只记录，不执行。离线聊天的发送操作仅写入临时文件。

```sh
PYTHONPATH="$PWD/scripts" xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
  dbus-run-session -- /usr/bin/python3 -B pilot-agent/tests/live_choice.py decisions --synthetic-only
```

11 个任务各一次。静态按钮 4/4，端到端中位 679 ms。推理中换色 4/4，中位 1323 ms，丢弃 4 个旧答案。空草稿、已有正确草稿和相似错误标题各一次，3/3。共 16 次 API 请求，往返中位 468 ms。固定选项限制了任务范围，正确率不能外推到真实聊天或任意桌面。模型置信度没有作为身份或授权依据。

## 并行取帧实测

`scripts/vision/stream_control.py` 的 Session 通过 Unix 套接字复用 MiniCPM-o 4.5 的视觉上下文。模型只看选取的画面区域。适配器限制可选控件，收到决定后用更新的画面检查区域与视图，再交给动作队列。

Windows 117 的随机色块匹配窗口独立记录了 9 次正确点击，其中最后 3 次使用该适配器。最后三轮从入队到读到第一张独立 PNG 分别为 44、34、30 毫秒，到取得动作回执分别为 1818、1828、1981 毫秒。两组时间均不包含入队前的模型推理。该实验只验证测试窗口的操作与并发取帧，无法据此估算网站登录成功率。
