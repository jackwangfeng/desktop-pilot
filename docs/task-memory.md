# DesktopPilot 本地长期记忆

在 0.18.0 中，命令行和常驻进程可以共用一个 SQLite 库。默认关闭。每个用户、设备和应用建议各用独立目录。当前匹配范围包括操作系统、目标类型、参数化目标、授权和回执，不能自动区分两个控件完全相同的应用或账号。

## 启用与查询

```sh
db="$HOME/.local/state/desktop-pilot/work"
pilot-agent --memory "$db" TASK.json MODEL.json --write --window 42
pilot-agent --memory "$db" --memory-title "报销单" TASK.json MODEL.json \
    --skills ./skills VALUES.json --anchor label Workspace \
    --request-id expense-20261224-01 --write --window 42
pilot-resident 8103 coder390 --adaptive --memory "$db" --skills ./skills --write
```

窗口、授权和业务请求 ID 需要按实际任务设置。CLI 的记忆参数放在任务文件之前，目标参数放最后。单独使用 `--memory DIR` 时从标准输入读一条 JSON，读到 EOF 后返回。它不打开桌面，不要求模型或写入桌面的权限。

```sh
echo '{"op":"set","key":"报销导出格式","text":"CSV"}' | pilot-agent --memory "$db"
echo '{"op":"set","key":"报销导出格式","text":"XLSX"}' | pilot-agent --memory "$db"
echo '{"op":"get","key":"报销导出格式"}' | pilot-agent --memory "$db"
echo '{"op":"remember","kind":"note","text":"导出前检查日期范围"}' | pilot-agent --memory "$db"
echo '{"op":"search","query":"报销","limit":10}' | pilot-agent --memory "$db"
echo '{"op":"recent","limit":5}' | pilot-agent --memory "$db"
echo '{"op":"status"}' | pilot-agent --memory "$db"
```

| 操作 | 行为 |
|---|---|
| set / get | 精确键，最长 128 字符。更正原子替换，返回新 ID。未知或已删除的键返回 found=false。 |
| remember | 追加 note、preference 或 environment。正文最多 4096 字符。 |
| search / recent | 字面子串，ASCII 不分大小写，支持中文。按 ID 倒序，最多 100 条。recent 可用 before 指定上一页最小 ID。 |
| recall | 传 task 对象、scope 和可选 values 对象，查看同类任务成功数、失败数、上次是否缺少回执及上次验证通过的控件顺序。 |
| forget | 传 id 删除单条。删除已被替换的旧 ID 不影响新值。 |
| retention | 传 days 设置 1 至 3650 天，默认 30 天。所有条目都受影响，包括事实。打开、执行命令或开始任务时清理过期项。 |
| clear | 只有 confirm 为 true 时清空条目。技能文件和请求去重记录独立保留。 |

常驻进程用一行 `{"op":"memory","command":{"op":"status"}}` 调用同样的命令。learn、replay、auto 可以带 memory_title。请将数据库目录放在当前用户私有位置。Unix 要求目录不对组和其他用户开放，自动创建时为 0700。Windows 需由用户目录 ACL 隔离。数据库未加密，手写内容和自定义标题明文保存，请勿写入密码。删除不能保证擦除系统备份或存储介质上的历史副本。

## 哪些信息会影响下一次决策

- 自动记录有执行报告的任务，包括时间、结果、错误码、耗时、执行模式、可用的请求统计和已确认动作的类型及序号。任务按库内随机盐生成指纹。默认不存目标原文、字段值、控件名、截图、窗口标题或点击坐标。准备阶段直接返回的错误和进程强杀可能没有报告。
- 使用明确的 values 时，字段值可以改变。能完整解析字段、值、按钮序列和回执的表单可跨措辞命中。其他任务仍按精确目标模板区分。只有 adaptive 会把统计和历史动作顺序放入模型上下文，名称从本次授权列表恢复。事实和笔记仅供显式查询。任务仍按当前控件、授权、字段绑定及回执检查。回执只证明配置的界面条件成立。
- 指定 --skills 才会自动选技能并在命中时跳过模型。删除记忆不会删除技能。需要防重的任务还应指定稳定的 --request-id。标记一旦占用即使进程崩溃也保留。macOS 本地表单可事先启用[字段恢复](field-recovery.md)。若无法确认已填内容或丢失提交回执，请核对应用，再决定是否发起新操作。

## 2026-12-24 验收

[Mac 原始记录](task-memory-mac-2026-12-24.csv)包含排查和复测共 72 行。初始诊断 3/12，单按钮入口不稳定，后两行离线任务缺少已学技能。诊断末段切换过二进制，不用于比较速度。统一 macOS 控件路径并在首次观察不稳定时有限重读后，复测 12/12，扩展测试 24/24，最终 release 构建 24/24。此前从无辅助功能权限的 SSH 环境启动时，列窗失败，没有执行任务。实际操作在已有权限的 Mac 交互会话中完成。

使用 [mac_task_memory.py](../tests/flows/mac_task_memory.py) 和 FixtureApp。每次重开窗口并启动新的 CLI。下表为最终构建从启动 CLI 到应用最后一次正确回调的毫秒数，每格仅一次。检查回调顺序、数量和每次回调的字段值。前两轮使用 BW coder390 27B，分开技能目录，共用任务记忆。后四轮不给模型配置，共用第二轮的四项技能，传入目标、授权、锚点和绑定。

| 轮次 | 单字段 | 双字段 | 三字段 | 四步向导 | 模型请求总数 |
|---|---:|---:|---:|---:|---:|
| 首次 | 1293.4 | 1011.1 | 1367.5 | 2071.0 | 7 |
| 仅历史提示 | 765.5 | 972.7 | 1321.2 | 2200.4 | 7 |
| 布局变化 | 182.5 | 294.4 | 370.0 | 537.7 | 0 |
| 新值，向导按钮移位 | 165.3 | 247.9 | 335.3 | 575.0 | 0 |
| 新值和新布局，向导按钮延迟 80 ms | 190.4 | 299.6 | 402.6 | 576.8 | 0 |
| 中文新值 | 200.6 | 276.2 | 331.8 | 416.8 | 0 |

16 次离线回放的混合中位数 315.7 ms。历史提示没有减少模型请求。固定顺序、硬件缓存和样本量都限制推断。该组没有重跑 MiniSkydive。[此前同机对照](miniskydive-2026-12-24.md)给两者的输入不同，不能证明长期记忆整体领先。

[故障、事实记忆与二进制哈希](task-memory-tests-2026-12-24.json)记录 Linux 和 macOS 各 14 项事实记忆测试，每端 1293 个新进程调用，包含插入 1000 条无关记录后查询。Linux 的 adaptive 14 项、resident 17 项通过。模拟应用中 260 次故障及并发测试均符合防重约定，重复写入 0 次。实际提交了 160 次，100 次在提交前中断后保守停手。后者仍需人工确认。未测试机器断电或 Windows。

```sh
cargo test --locked -p pilot-agent
cargo build --locked --release --bins -p pilot-agent
python3 -B pilot-agent/tests/memory_facts.py target/release/pilot-agent --gaps 10,100,1000 --jobs 4
python3 -B pilot-agent/tests/memory_tasks.py target/release
python3 -B pilot-agent/tests/crash_retry.py target/release/pilot-agent --repeat 10 --jobs 4
```

## 与 MiniSkydive 下一轮对照

[MiniSkydive 的历史模块](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/context/history_store.py)已有启动摘要、时间段回看和文本搜索。当前优先验证三项差异。

1. 在中断后读回应用状态，核对已完成字段和业务回执。先看重复提交、漏做和正确续做，再看耗时。
2. 把应用和账号身份纳入匹配。换说法时用语义检索提候选，仍按授权、锚点和实际控件验证，测错用率。
3. 同一模型、限时和计时起点，各跑默认接口与同等信息两组。双方分别开关记忆，换新应用和未见过的流程。将参数抽取与检索时间计入，总结成功率、误操作、模型调用和 P90，保留所有超时样本。
