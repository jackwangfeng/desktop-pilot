# 自适应桌面决策

`pilot-agent` 的 `adaptive` 是可选的模型提供方。适用于支持 OpenAI 风格流式聊天接口的本机服务或回环隧道。已知任务可先查技能库，命中后本地回放。写操作需要显式传入 `--write`，发送画面需要 `--images`。

## 在隔离窗口上试用

编译 pilot-agent 和 pilot-cli，把可执行文件放在同一目录。准备一个有 City 和 Team 输入框、Apply 按钮、提交后出现 Completed 标签的测试窗口。下例要求 City 标签在整个任务中可见且唯一。按实际配置修改模型名、端口和窗口号。

```sh
echo '{"provider":"adaptive","port":8103,"model":"coder390"}' > model.json
echo '{"goal":"Fill City with Rome and Team with Hazel, then press Apply once","allow":{"set_text":["City","Team"],"invoke":["Apply"]},"expect":{"role":"label","name":"Completed"}}' > task.json
echo '{"City":"Rome","Team":"Hazel"}' > values.json
pilot-agent task.json model.json --auto-skill form.json label City values.json --write --window 42
```

在新的同类窗口重复调用，已保存的技能可以跳过模型。常驻进程可用 `pilot-resident 8103 coder390 --adaptive --write --skills DIR`。每次 learn 前先 prepare，learn 请求中传入 values。auto 的 values 同样生效。缺少绑定或模型填反字段时不保存技能。必须把所有必填字段列入 values。普通单次调用不提供这层业务校验，授权清单只约束可写的范围。

## 执行约束

- 快速模式请求关闭思考，逐行解析完整 JSON。允许流式填入多个字段。每个字段都重新观察并检查授权、字段名、内容和先前操作。点击和按钮要等流正常结束且没有多余指令才执行。字段写入不会因后续指令错误而回滚。
- 模型请求 review、重复填同一字段，或连续等待时出现长度为 1 至 3 的重复画面序列，会启动单动作复核。复核请求打开低强度思考，能否生效取决于后端。每个任务最多 2 次复核、16 次模型请求、8 个写动作。点击后的回执超时和结果未知不会触发重发。
- 推理等待中约每 150 ms 复查授权窗口或画面，核对尺寸、控件、目标标识和位置。有图模式按整张 PNG 比较，闪烁光标也可能使提案失效。连续三轮因变化丢弃会报 screen_unstable。画面复查耗时单列 poll_ms，模型计时剔除这部分。
- Ctrl+C 可打断等待，观察阶段取消报 cancelled。发送后失去确认报 outcome_unknown，先检查应用实际状态。报告的 steps 保留已确认动作种类与计时。不会自动重启中断的任务。
- 请求把稳定的任务和视图放在变化的历史之前，将连续只读标签合并为有序列表。服务端支持时可以复用前缀。prompt_tokens 和 cached_tokens 只汇总收到的用量，null 表示服务端没有报告。当前通用接口仍会在新请求中发送所需的图片，没有跨请求图片引用协议。

## 回归测试

```sh
cargo test --offline -p pilot-agent
cargo build --offline -p pilot-agent --bins
python3 -B pilot-agent/tests/adaptive_faults.py target/debug/pilot-agent --repeat 20
python3 -B pilot-agent/tests/resident_faults.py target/debug/pilot-resident --repeat 3
```

两个故障脚本只在 POSIX 上使用，自动创建隔离目录、假 CLI 和回环 SSE 服务。不会连接真实桌面。真实 macOS 测试按[同机对比说明](miniskydive-2026-12-24.md)准备 FixtureApp、命令行工具与测试目录，复制 tests/flows/mac_adaptive.py 后运行 `python3 mac_adaptive.py 38491`。端口为模型在 Mac 上的回环端口。每个任务重新开窗，第二次改变位置和字段顺序，按应用日志核验字段、动作顺序和次数。

## 2026-12-24 验证记录

Linux 上针对 Rust 执行循环跑通 37 项测试，其中一项逐个核验独立编写的 28 组流式响应。[故障测试明细与二进制摘要](adaptive-faults-2026-12-24.json)记录了本地假 CLI 和 SSE 服务下的 14 种直接调用故障和 17 种常驻任务故障，调试版各重复 20 轮。前者 280/280，后者 340/340。随后为填表后的模型请求补充剩余权限列表，用最终 release 二进制各复跑一轮，14/14 和 17/17。这里的通过包括按预期拒绝非法输入、取消任务、停止不确定的派发。不能解读成真实桌面任务成功率。

Mac 和模型的联调还暴露了两个问题。

1. 另一个提示词版本在四次首次学习中三次多发了指令，触发 trailing_action。保留拦截并撤下这版提示词。当前实现仍可能受到模型输出格式影响。
2. 在模拟控件页面上给第一条快路响应注入 review，BW 真实模型接管复核后，一度只返回字段，没有完成指令。增加剩余权限后这次合成流程通过。此项仅测复核分支，不能说明真实模型主动触发了复核。

使用 BW 的 coder390 和模拟控件页面观察 vLLM 的服务端计数。连续两次相同短任务各 302 个提示 token，均未观察到命中。另一个模拟页面附加 499 个只读标签，两次各 3691 个提示 token，第二次服务端前缀命中计数增加 1600。两段时间内查询增量与各次请求的输入长度相符。服务端计数为进程级汇总，单次 SSE 没有返回 cached_tokens。没有据此推算延迟收益。

[七次开发迭代的 Mac 原始行](adaptive-mac-2026-12-24.csv) 保留了失败和回放数据。每种场景只在首次学习通过后测试回放。各迭代的代码和提示词有变化，不能合并计算当前版本的成功率。模型用量以学习报告的 requests 为准。app_ms 从发起 CLI 到应用最后一次正确回调，含 CLI 启动时间，return_ms 从内部执行循环开始，两列起点不同。
