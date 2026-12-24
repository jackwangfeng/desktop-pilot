# Mac 单字段搜索的决策与执行对照

在 167 上将 Freefall 67d3757 的 FixtureApp 复制到独立目录，在 `search()` 的入口记录系统运行时间、搜索次数和收到的词。通过应用外的辅助功能接口另读结果标签。一次成功必须有且仅有一次搜索、词完全匹配、结果标签正确且客户端报告成功。每次重新打开应用，同一组用同一个词，交替先后顺序。环境为 macOS、BW coder390 和原生 Swift 客户端。没有部署到用户安装目录。

## 结论

只看这项已预热的单字段搜索，保留方案的两步派发中位数接近 Freefall，慢样本仍有差距。单次请求的表单规划器比此次 Drive 的通用规划流程更早触发了搜索。所有数字都来自实验版。

| 指标 | DesktopPilot | Freefall | 样本 |
|---|---:|---:|---:|
| 取得两步方案，中位数 | 265 ms | 541 ms | 8 对 |
| 模型任务触发搜索，中位数 | 330 ms | 583 ms | 8 对 |
| 模型任务确认完成，中位数 | 407 ms | 1575 ms | 8 对 |
| 预设两步派发，中位数 | 44.4 ms | 45.0 ms | 36 对 |
| 预设两步派发，最近秩 P95 | 54.0 ms | 48.0 ms | 36 对 |

模型对照取 blind，双方都成功 8/8。执行对照合并采用同一执行路径的 blind、confirm、split，分别为 8、12、16 对。每组输入不同，双方都成功 36/36。三个批次的派发中位数分别为 42.25 对 42.5、48.17 对 46、43.23 对 45 毫秒。按每个词先算 DesktopPilot 减去 Freefall，再取中位数为 +0.49 毫秒，配对自助法 95% 区间约为 −0.88 到 +1.86 毫秒。未预设非劣效界值，不能据此证明统计等效。P95 取第 35 个有序样本，样本量有限。

split 同时记录了 native_ms。DesktopPilot 从核对窗口开始，计入 Rust 授权、控件身份检查、内容校验及 AX 调用，结束于操作返回。两步相加中位数为 41.81 毫秒。对照取 Freefall 的 executeElement 两步自报时间，中位数为 45 毫秒。此轮的内部计时与另两轮的外层计时不能混合。

复核命令为 `python3 scripts/summarize-form-lab.py`。统计脚本保留同名配对，按词重采样 10000 次，仅反映当前任务的样本波动。控制测试 `pilot-agent/tests/form_mac.py` 在真实 Mac 上验证只读写入、未填写先提交、过期请求、二次填写均被拒绝。

## 怎样读数据

[逐次结果](freefall-form-lab.csv)中的时间单位均为毫秒。按阶段分别取中位数，不能直接相加。

- `form` 是 DesktopPilot 的实验规划器。预先授权一个空白文本框和一个按钮，模型看到控件表及自然语言目标，一次决定是否完成这两步，并返回待填写的原文。Rust 验证动作、原文、回执和执行历史。应用端在每次操作时检查窗口、前台进程和控件身份，点击前再次核对原字段内容。两秒内复用初始控件表，点击后重新读取回执。不会借用另一应用的窗口。
- `ff` 是 Freefall 的 Swift Drive 客户端，采用原生流式规划，输入包括测试窗口画面和控件。四种路径都使用相同的 FixtureApp。两种模型模式同用一个模型，但提示词、可见信息、协议、推理服务连接路径和动作限制不同。比较的是这两条工作流。模型返回错误时不会自动重新提交。
- `plan_ms` 从发出模型请求到取得足够完成两步的方案。DesktopPilot 包含 curl 和 JSON 校验。Freefall 使用 Brain 日志中第一轮第二行的 line_done_t 减 request_t。客户端的 inf 只到该行开始生成，不适合直接比较。Freefall 可在第二行完成前开始执行第一行。
- `app_ms` 从预热后提交任务到测试程序进入 search 函数。DesktopPilot 在传入任务前取时，Freefall 在检测到已刷新的 input.text.append 日志后取时，约每毫秒轮询一次，检测延迟可能略微缩短 Freefall 的测量值。两者都在同一台 Mac 上用系统运行时间。此列在模型模式下适合比较触发搜索的快慢。
- `done_ms` 到客户端确认完成，排除外部核验。DesktopPilot 用调度器计时，Freefall 用客户端的 task done 减 input.text.append。
- `fixed` 是 DesktopPilot 的两条预设动作，`direct` 是 Freefall 的 elements 后台模式。纯执行比较仅使用 `dispatch_pair_ms`，分别为 Rust 从派发到收到回执的两段微秒计时之和，以及 Freefall 自报的两条原生命令时间之和，后者每条精确到整数毫秒。双方都不计预先读取控件的时间。两者边界仍有差别，DesktopPilot 包括 CLI 通信。direct 的 app_ms 包含启动应用进程，fixed 使用已连接会话，不以这两列宣称执行器领先。模型模式下的派发耗时也不能视为纯执行测试。

## 版本和适用范围

初测 measured 使用每步全树校验，fast 开始使用短期控件引用，boost 改成针对当前窗口查询，sync 同步处理不抓图的本机控件请求。blind 用八个新词交替比较四条路径。duel 额外试了批量读取属性和调整线程优先级，效果变差，未采用。confirm 是保留版本的固定动作复测。部分复测期间还在进行默认构建检查，无法排除系统负载影响。final 实验省去插入前的属性支持查询，16 对中位数为 47.48 对 44 毫秒，未保留。split 恢复原先的检查并增加原生计时。另有一次调试记录 attempt，曾尝试跳过聚焦，Citrus 输入被拒绝，没有搜索，未采用。前期测试另见[控件与截图实验](freefall-executor-notes.md)。

所有关键词都是同一任务的重复测量。实验仅适用于可核对控件和回执的单窗口应用。缓存期间无法覆盖只在像素中呈现的信息和无关控件的变化。没有加入真人键鼠接管，不能直接用于敏感提交。暂不作为通用桌面、网页或其他平台的性能结论。

## 本机实验入口

仅在隔离测试构建中给 macOS host 的 Swift 编译参数添加 `-D PILOT_FORM_LAB`。保持正式版默认设置。单独编译 `cargo build --release -p pilot-agent --example warm_form`，把示例可执行文件、pilot-cli、配套的 libpilot_host.dylib 放到同一实验目录。在已授权的终端上选择测试窗口编号，运行 `PILOT_LOCAL_AX_ONLY=1 ./warm_form XID form --write`。收到 READY 后由测试程序立即写入一行 JSON，使用本机回环地址上已配置的模型服务端口。启动前确认窗口独占、无其他用户操作。

```json
{"model":"coder390","port":38103,"task":{"goal":"In FixtureApp only, enter the exact text Orchid in the search field, then press the Search button once. Stop when Results for Orchid is shown.","allow":{"set_text":["Search"],"invoke":["Search"]},"expect":{"name":"Results for Orchid","role":"label"}}}
```

把模式改为 `fixed` 时，保留 task 并提供顶层 `actions` 数组，例如 `[{"op":"set_text","name":"Search","value":"Orchid"},{"op":"invoke","name":"Search"}]`。每次运行只接受一个任务。实验不改变其他客户端的截图校验。
