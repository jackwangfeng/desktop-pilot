# 桌面状态、动作队列和模型流

在同一个已授权的整桌面会话中使用。单步继续用 look、act，已明确的短计划可直接用 flow。模型逐步产生动作、需要中途停止时才启动队列。只读会话可查状态和订阅画面。

| CLI 子命令 | MCP 工具 | 用途 |
|---|---|---|
| runtime_state | desktop_runtime_state | 读状态和近期事件，不刷新视图 |
| queue_start | desktop_queue_start | 用当前 view 建立一个队列 |
| queue_push | desktop_queue_push | 向外层控制的队列追加一条 |
| queue_finish | desktop_queue_finish | 结束追加，继续执行已接受动作 |
| queue_cancel | desktop_queue_cancel | 停止尚未发送的动作，查看已发送记录 |

命令格式为 `desktop-pilot session 子命令`。有参数的命令从标准输入读取一个 JSON 对象。原生 pilot-cli 远程 session 在每行对象里增加同名 op。MCP 使用表中工具名，参数不带 op。

## 看状态

look 的 desktop_state、runtime_state 的 state 和订阅 state 共用同一份状态。seq 为当前画面序号，revision 在焦点、窗口、权限或已观察的控件变化时递增，动画本身不增加 revision。controls_seq 表示最近控件观察来自哪一帧，0 表示缺少当前上下文的控件。last_input 是最近一次派发或未知结果，不能当业务回执。断线会清空当前上下文。

state.scheduler 属于当前队列或最近已结束的队列。先核对 queue。open 接受输入，draining 正在清空待执行项，complete 表示动作均已派发，stopped 要查看 reason。accepted 是入队数量，completed 和 actions 是已发出的动作，discarded 是停止时丢弃的待执行数量。只有 verified=true 才代表指定的新控件唯一出现。outcome_unknown 表示动作可能已发送，禁止重放。发生异常先读 runtime_state，再 look 核对现场。

## 外层模型按行提供动作

下面是原生长连接的格式示例。每行必须使用当前真实返回的 view、queue 和控件 ID。调用方只提交获授权的动作。

```jsonl
{"op":"queue_start","view":"CURRENT_VIEW"}
{"op":"queue_push","queue":"RETURNED_QUEUE","index":0,"step":{"id":"c0","action":"set_text","value":"示例"}}
{"op":"queue_push","queue":"RETURNED_QUEUE","index":1,"step":{"id":"c1","action":"invoke"}}
{"op":"queue_finish","queue":"RETURNED_QUEUE"}
{"op":"runtime_state"}
```

要取消，发送 `{"op":"queue_cancel","queue":"RETURNED_QUEUE"}`。取消不能撤回在途动作。一个会话同时只有一个队列，最长 30 秒，最多 8 个不同的原生控件。index 从 0 连续递增。控件必须在初始完整表中可用，执行前再检查身份、焦点、画面和权限。控件表不完整时不要猜测目标。需要切换页面或出现新的目标时结束当前队列并重新 look。普通前台操作会中断当前队列。等待期间用 runtime_state 或 sample，避免误用 look。

## 本地模型选择已授权动作

Linux 上明确要求模型参与时可给 queue_start 传下列字段。先从真实 look 生成有序 steps，所有动作和输入值都要在用户授权内。expect 可省略。只传递非敏感的 goal，模型能看到目标文字、动作类型和索引，执行器不会把 steps 的 value 或画面发送给这个接口。

```json
{"view":"CURRENT_VIEW","model":"coder390","goal":"填写城市后点击查询","steps":[{"id":"c0","action":"set_text","value":"示例"},{"id":"c1","action":"invoke"}],"expect":"查询完成"}
```

本地服务端点为 127.0.0.1 的 28103 端口，支持 coder390 和 coder390-bf16。收到一条完整选择即可执行，不等待完整回复。索引必须与预授权顺序相同。模型可以暂停，不能更改值、跳步或增加操作。模型控制的队列自动结束，仅需查询状态或主动取消。

## 实时图像模型桥接

`desktop-pilot session drive` 是 POSIX 下的双向 JSON 行适配器。可信程序写入第一行，包含 view、steps、可选 expect、streams 和 max_fps。streams 必须包含 state，默认仅 state 和 events。只有获准向该模型提供桌面画面后才加入 keyframes 或 video。不要把第一行的私密值提供给模型。

启动后 stdout 先返回队列号和去掉 value 的候选动作，随后持续返回订阅样本和入队回执。模型端按行写入 `{"select":0}`、`{"select":1}` 等，最后写入 `{"finish":true}`，要中断则写入 `{"pause":true}`。保持读取 stdout 直到收到终态。连接中断或非法输入会请求取消，必要时从独立的同会话客户端核实状态。桥接器使用本地标准输入输出，外部模型客户端负责其厂商协议和媒体转换。MCP 客户端可用 subscribe、sample 和队列工具实现同样的循环。
