# DesktopPilot 与 MiniSkydive 同机对照

2026-12-24 在同一台 Apple Silicon Mac 上测试。使用 [MiG-NJU/MiniSkydive 的 71742ef](https://github.com/MiG-NJU/MiniSkydive/tree/71742efba690059208d39fcbf070f58c3f7e0af2) 和 DesktopPilot 0.18.0-dev 工作区版本。测试对象是[本地 AppKit 测试窗口](../tests/flows/Fixture.swift)。[40 条记录](miniskydive-2026-12-24.csv)由 Claude 通过 A2A 独立复核分组和中位数。

## 预先给定动作

每格 4 次，交替先后顺序，半数改变初始布局。两边各 16/16。下表是动作开始到最后一个正确应用回调的中位数，单位为毫秒。按顺序核对所有按钮、回调次数和每次回调时的全部字段值。

| 任务 | DesktopPilot | MiniSkydive |
|---|---:|---:|
| 单字段搜索 | 77.2 | 161.4 |
| 双字段填写后应用 | 157.3 | 229.3 |
| 三字段填写后应用 | 236.3 | 292.4 |
| 填写后按四次不同按钮 | 553.1 | 297.5 |

双方都先用 AX 获取初始窗口和控件。DesktopPilot 使用 pilot-cli 前台 AX 会话，每个后续动作重新观察。MiniSkydive 使用上游 Swift QuartzActionExecutor，测试程序把首帧控件的位置转换成点击坐标，并检查事件仍发给测试进程。向导的按钮虽然会销毁重建，但位置固定，MiniSkydive 可以复用首次定位结果。没有测按钮移位或延迟出现。这里体现两种操作方式在已知流程下的差异，不能推断视觉定位耗时。

## 同一模型自主操作

双方使用同一台 BW 的 coder390（Qwen 27B），相同英文任务目标，逐题重建会话，不复用已学技能。下表为完整复测每格 **1 次** 的应用回调时间，单位为秒，双方各 4/4。

| 任务 | DesktopPilot | MiniSkydive |
|---|---:|---:|
| 单字段搜索 | 0.804 | 3.545 |
| 双字段填写后应用 | 0.924 | 5.805 |
| 三字段填写后应用 | 1.184 | 8.308 |
| 四步向导 | 1.972 | 11.933 |

DesktopPilot 从 prepare 前计时，通过 pilot-resident discover 读取授权控件，前三题分别用 1 次模型请求生成多步动作，向导用 4 次。MiniSkydive 从 submit_text 前计时，使用上游 SkyDiveRuntime、流式模型客户端及 Quartz 执行器，测试适配器按需采集测试窗口 JPEG，限制为窗口内点击和指定测试值输入。四题分别走了 4、6、8、5 个快速步骤，包含部分完成指令，另有慢速复核。运行时最多 8 步、25 秒。未使用麦克风、脚本工具、连续全屏视频或原版应用的常驻界面。

两条链路的输入、权限、准备和完成判定不同。CSV 中 setup_ms 单列准备，return_ms 为各自接口返回，不能直接等同。主要指标 app_ms 不含最终回调之后的复核。此次仅说明在控件完整的合成表单上，合并模型请求能减少等待。没有验证真实网站、语音打断、无控件画布或跨应用任务。

第一次带模型的测试，MiniSkydive 在向导里直接输入，测试程序因未读到系统级焦点控件而拦截。改为核对前台进程和其焦点窗口后重跑全部四题。保留[首次带模型的记录](miniskydive-2026-12-24-initial.csv)，其中向导的执行器退出码 5 来自测试程序，不能算作 MiniSkydive 自主决策失败。预先给定动作的测试使用初版焦点检查。

## 复测

在独立的 macOS 交互桌面上使用已授权的终端。将 tests/flows 下的 mac_routines.py、mac_skills.py、mac_mini.py、mac_mini_model.py 和 score_mac_mini.py 放在测试目录。准备 pilot-agent/target/release 下的 pilot-resident、pilot-cli 和 libpilot_host.dylib，以及 /Applications/DesktopPilot.app 中的 pilot-cli 供枚举窗口。将 Fixture.swift 编译为 mini71742/FixtureApp.app，标识符为 ai.freefall.fixture，使用本地签名。

将 [MiniBench.swift](../tests/flows/MiniBench.swift) 和上游 app/Sources/MiniSkydiveKit 下的 Core/MiniSkydiveTypes.swift、Input/QuartzActionExecutor.swift 放到 mini71742 目录。使用 Python 3.11 以上版本及上游依赖。MINI 指向该提交的源码目录，PORT 为 BW 模型在本机回环地址的转发端口。使用不含代理设置的终端。

```sh
swiftc -O -parse-as-library mini71742/{MiniBench,MiniSkydiveTypes,QuartzActionExecutor}.swift -o mini71742/run
python3 -u mac_mini.py > executor.log
PYTHONPATH="$MINI/src" python3 -u mac_mini_model.py "$PORT" > model.log
python3 score_mac_mini.py executor.log model.log new-results.csv
```

## 连续翻页的源码核对

以下链接固定到实测提交 71742ef，范围限于 macOS 客户端和 Python 运行时。

- [QuartzActionExecutor.swift](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/app/Sources/MiniSkydiveKit/Input/QuartzActionExecutor.swift#L137-L173) 把帧内坐标换算到屏幕，移动后等待 12 ms，再按下并等待 22 ms 后释放。四次单击仅显式等待就有 136 ms。执行器返回成功不能证明应用已翻页。因此计时以测试应用记录的最后一次正确回调为准。
- [对比脚本](../tests/flows/mac_mini.py) 把第一帧按钮中心复用四次。这只适合原地换按钮。MiniSkydive 的完整运行时可以根据后续画面重新选点，固定坐标的结果不能外推到动态向导。
- [实时会话适配](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/llm/realtime_bridge.py#L408-L459) 另有两条路径。Gemini Live 发送 JPEG，连续推帧至少间隔 750 ms，变化率低于 1.5% 时至少间隔 3 秒。OpenAI Realtime 记录画面是否更新，需要时附上 JPEG 图片。这里描述的是该提交的客户端实现，两条路径均未用于本轮测试。
- [模型请求](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/llm/client.py#L192-L227) 的快慢两路都使用同一个模型配置。快路开启流式输出，后端支持时关闭思考。复核路要求 JSON，并在支持时打开低强度思考。[上下文管理](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/context/memory.py#L258-L319) 优先保留开头和近期交互，整块淘汰中段历史，减少对已有模型前缀缓存的扰动。
- [流式执行](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/agent/runtime.py#L1209-L1307) 用行解析器和异步队列连接模型与串行执行器。首条完整命令可以先执行。发生中断时保留已执行的命令记录。同一批中较晚的动作不一定看到前一条的结果。
- [画面采集](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/app/Sources/MiniSkydiveKit/Capture/ScreenCaptureEngine.swift#L370-L414) 对连续流限频，变化块占比低于 0.4% 时通常只保留 2 秒心跳。[动作后确认](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/agent/runtime.py#L459-L502) 优先主动取新帧，按时间戳过滤旧画面。默认[配置](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/config.toml#L59-L74) 对包含实际 GUI 操作的非纯等待步骤设置 180 ms 稳定时间，纯执行器测试没有这项等待。
- [复核逻辑](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/agent/runtime.py#L1429-L1483) 检测重复动作序列、完成声明和步数上限，再决定进入慢速复核。[客户端](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/llm/client.py#L229-L250) 探测服务端图片去重支持，在缓存失效时补传。代码具备该功能不代表本轮模型服务命中了缓存。

## macOS 连续翻页实验路径

[二十次交错对比及六次回放的逐次数据](miniskydive-wizard-2026-12-24.csv)。两边都给定计划，首帧准备完毕后开始计时。每轮重新启动应用，偶数轮改变布局。成功样本取中位数和最近秩 P90，失败单列。

| 路径 | 正确完成 | 中位数 ms | P90 ms |
|---|---:|---:|---:|
| DesktopPilot 前台按钮实验路径 | 8/10 | 215.7 | 231.0 |
| MiniSkydive 原生 Quartz | 10/10 | 279.2 | 287.1 |

DesktopPilot 第 1、9 轮返回 window_changed，测试应用没有记录第一步按钮回调。没有剔除失败重跑补数。MiniSkydive 的试验适配器额外核对前台进程和命中位置。按完成率优先的标准，本轮 MiniSkydive 领先。

实验仅在明确指定目标 bundle、前台可写、启用控件转场且按钮直属窗口时尝试。核对焦点后向指定进程投递空格键，等待旧按钮脱离窗口，投递后不补发。应用内部仍可能自行切换焦点，键盘激活也不适合常驻按钮。默认路径保留 AXPress。请仅在隔离的测试桌面上复现。

另用 pilot-resident 回放相同计划，计时从 prepare 之后的 replay 开始，包含新一轮观察。固定、移位、每次额外延迟 80 ms 并移位各 2 次，全部通过，未触发诱饵。动态布局没有同口径 MiniSkydive 数据。复测时补齐 mac_wizard.py 和 score_wizard.py。

```sh
PILOT_AX_BUTTON_BUNDLE=ai.freefall.fixture FLOW_TRIALS=10 python3 -u mac_mini.py Wizard
PILOT_AX_BUTTON_BUNDLE=ai.freefall.fixture python3 -u mac_wizard.py 2
```

### 前台信息复查后

另一次插桩诊断在首次写入前复现了 window_changed，触发点是进程是否存活及前台应用信息的联合检查。对前台模式中缺失的应用信息增加最多四次只读复查，等待预算合计 30 ms。已知前台进程不匹配、目标已终止或窗口身份不符时仍然停止。没有重试写入。去掉插桩重新编译后，用同一脚本交错[复测 20 轮](miniskydive-wizard-recheck-2026-12-24.csv)。

| 路径 | 正确完成 | 中位数 ms | P90 ms | 含准备中位数 ms |
|---|---:|---:|---:|---:|
| DesktopPilot 前台按钮实验路径 | 10/10 | 199.45 | 207.4 | 350.05 |
| MiniSkydive 原生 Quartz | 10/10 | 287.4 | 295.1 | 447.55 |

本轮每对的应用回调时间均为 DesktopPilot 更短，中位数降低 30.6%。含准备按各轮 setup_ms + app_ms 计算，DesktopPilot 首轮准备耗时 768.2 ms，合计 965.1 ms，含准备赢了 9 对。双方准备步骤不同，MiniSkydive 在测试脚本中也用 DesktopPilot 读取首帧坐标，因此不能据此判断两款应用的真实启动速度。10 次未复现不足以证明窗口变化问题完全消失。结果只代表四步固定位置向导，未开启模型，未更改已安装的桌面应用。

## 重启后的记忆和技能复用

MiniSkydive 71742ef 默认支持[持久化桌面历史与最近记忆恢复](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/config.py#L104-L106)。[运行时初始化](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/agent/runtime.py#L68-L98) 将[历史摘要](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/context/history_store.py#L537-L598)放入模型上下文。摘要可包括成功动作的文本。模型在[复核时还能调回历史片段和画面](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/src/skydive_agent/agent/runtime.py#L1649-L1685)。仓库提供的 [SKILL.md](https://github.com/MiG-NJU/MiniSkydive/blob/71742efba690059208d39fcbf070f58c3f7e0af2/plugin/skydive-computer-use/skills/skydive-computer-use/SKILL.md) 是工具使用说明。在这里检查的原生执行器、Python 运行时和记忆模块中，未找到从已验证动作自动生成参数化、免模型回放技能的机制。

[跨会话测试](../tests/flows/mac_memory.py) 每题各建一个独立目录，同题保持相同目标和值。每轮重新打开测试应用和运行时，第一轮不带历史，第二轮保持布局，第三轮改变字段位置和多字段顺序。MiniSkydive 三轮均启用持久存储和恢复，记录启动摘要是否装入以及快路和复核接口调用次数。DesktopPilot 使用 [adaptive](adaptive.md) 学习并验证，后两轮显式指定同一份技能文件和字段绑定，无实验按键开关。没有测试自动从多个技能中挑选正确文件。两边均用 BW coder390，测试应用记录每次按钮回调并核对所有字段。

DesktopPilot 从启动 CLI 前计时。MiniSkydive 从 submit_text 前计时，之前的执行器启动和加载摘要记在 setup_ms。app_ms 截止到最后一次正确应用回调，后续复核仍计入模型调用次数。两种路径在控件、图片、业务约束、准备开销上均有差异。每格只有一次观测，不能从首轮和后续的差值单独推断记忆的因果作用，也不能外推到真实网站。

复测时按上文准备依赖，另复制 mac_memory.py 和 mac_adaptive.py。使用全新目录，不与个人历史混用。

```sh
PYTHONPATH="$MINI/src" python3 -u mac_memory.py "$PORT" > memory.log
python3 score_memory.py memory.log memory.csv
```

### 2026-12-24 跨会话结果

[24 次逐条结果](miniskydive-memory-2026-12-24.csv)。每格为 DesktopPilot / MiniSkydive 的应用回调毫秒数。

| 任务 | 首次 | 重开，同布局 | 重开，布局变化 |
|---|---:|---:|---:|
| 单字段 | 735.9 / 3329.1 | 182.4 / 2192.1 | 190.4 / 3576.2 |
| 双字段 | 968.2 / 4580.7 | 256.0 / 4586.9 | 303.8 / 4730.3 |
| 三字段 | 1266.8 / 6860.6 | 311.3 / 6975.6 | 382.2 / 超时 |
| 四步向导 | 2135.7 / 11249.2 | 395.5 / 13249.9 | 525.9 / 11807.9 |

首次各通过 4/4。DesktopPilot 四次首次学习分别请求模型 1、1、1、4 次。八次回放都通过，均未请求模型。MiniSkydive 八次重做都检测到 prior_memory_digest，都再次调用快路和复核接口，七次通过。三字段变更布局后一次触发 25 秒上限，没有记录到提交回调。适配器有动作范围、输入值、操作次数和总时间限制，不能断言失败由记忆引起。点击序列和字段值均按应用日志验收。

本轮只比较同任务跨会话复用。MiniSkydive 的输入为目标和截图，DesktopPilot 获得了控件、授权范围和用于校验的字段绑定。没有测试 MiniSkydive 的语音、实时会话和脚本工具，也没有验证开放式任务下两者谁更强。
