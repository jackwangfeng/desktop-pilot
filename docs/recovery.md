# AI 操作失败恢复与复核

2026 年 12 月 21 日，测试使用真实 Chrome、隔离的 Xvfb 桌面、BW 上的 Qwen3.8-27B-Coder390-BF16 和 Freefall Brain 67d3757。网页控制器的改动在 `scripts/web_stream.py`、`scripts/web_recovery.py` 和 Chrome 适配器中。原生远控的组合命令单独在 Rust 中实现。[CLI 和 MCP 参数](ai-client.md)

## 结果

| 测试 | DesktopPilot | Freefall Brain |
|---|---:|---:|
| 公开网页，20 站各一次 | 19/20 | 15/20 |
| MiniWoB++ 原种子 31937、60251 | 12/12 | 4/12 |
| MiniWoB++ 新种子 41879、73013 | 12/12 | 6/12 |

公开网页中，两边都成功的 15 项里，DesktopPilot 有 14 项先达到稳定正确状态。按 DesktopPilot、Freefall 顺序，页面稳定达标中位时间为 657、946 毫秒，控制器结束为 1596、1254 毫秒。7 对任务原始首帧像素和初始控件相同。582 毫秒是有耗时记录的任务中，每项复核累计用时的中位数，含模型复核及部分等待，不含加载前的等待。

DesktopPilot 未通过的任务为 geo。DesktopPilot 的错误完成报告有 0 次，Freefall 为 1 次。错误完成报告指控制器返回 done 且网页判分失败。两边都有可能操作正确但没有报告完成。GeoGebra 齿轮点击后未观察到设置面板，DesktopPilot 停在无进展状态。

开发中的对照轮也有失败。严格等待整个页面加载完成时，DesktopPilot 通过了 15/20，Freefall 通过了 14/20。三站等待超时，另有 WordCounter 启动超时和 GeoGebra 失败。改为等待 DOMContentLoaded 后，WordCounter 和 IANA 单独复跑时双方均成功，未用这些记录替换任何整轮数据。最后一轮三个套件各遇到一次 BW 隧道在可用前断开，已整批重启对应套件。没有把技术中断批次当作有效对局。

公开网页每站一次，页面加载后断网。双方使用相同的可见控件提取和 Rust 键鼠执行器，分别启动新浏览器，在同一批中串行调用模型。网页内容可能随时间变化。独立评分脚本在隔离环境记录目标条件的变化，核对结尾状态和路径，未启动的任务也计失败。模型看不到评分条件。稳定达标时间取最后一次达到正确状态的时刻。控制器时间包含观察、规划、执行和退出前复核，二者不能相加。速度只比较双方均成功的同一任务。[网页逐项 CSV](recovery-web.csv)

MiniWoB++ 使用同样六类任务的四个种子，原生评分要求回合结束且原始奖励为 1。执行器只读回合是否结束，不依赖奖励做决定。第二组是首次用于这一轮开发的种子，仍属于相同任务模板。后续网页加载等待和延迟读回仅用于普通网页，MiniWoB++ 在回合结束时退出。两套数据分别冻结脚本，不能合并为一个成功率。[MiniWoB++ 逐项 CSV](recovery-mini.csv)

## 验证过程

- 顺序点击中，两个控件相叠。中心被挡时在可见边缘找一块 5 × 5 的可点区域，派发前重新做命中检查。原种子 31937 从失败变为通过，用时 419 毫秒。
- 分页时从当前页标记和按行排列的链接估计结果位置。首页记录页容量，末页缺项时仍按原容量计算。模型发起导航后重新观察。第 9 条结果从 12.10 秒耗尽轮次，变为 1.22 秒通过。非等长分页和复杂网格仍可能估错。
- 表单发生变化时，旧控件失效就丢弃剩余指令。在 GigaCalculator 中，选择单选项使原输入框失效，执行器重读后填入两个字段。遇到重复操作、持续无变化或需要确认的提交则限制继续写入。提交识别依赖名称和 Enter 键，无法覆盖所有自定义交互。
- 模型报告完成后，另一次只读请求使用相同模型检查新截图和变化内容。程序把引证的字段或文本逐个和新观察核对。无变化、引用无效、服务不可用时不能据此确认成功。这个检查仍可能误判，独立网页评分优先。
- 单次输入若被清空，需要先读到正确值，再确认原字段、位置、初始空值和控件状态匹配，才能重新规划同一条输入。遇到其他人的输入或提交结果不明时停止。仅允许补填一次。延迟回读的目标时间为输入完成后 1.5 秒，无法保证更晚不会变化。
- 实际 Chrome 故障用例中，独立评分在第 400 毫秒看到正确内容，第 1408 毫秒发现清空，第 2297 毫秒看到恢复。第二次复查通过后在第 3854 毫秒退出。此用例单列，不计入网页成绩。

## 远控验收

Rust CLI 的 `act_and_wait` 和 MCP 的 `remote_act_and_wait` 只派发一次动作，随后查找新的唯一启用控件。预先存在的同名结果会阻止写入。丢失响应、超时或结果不唯一时，客户端不会自动重发。窗口显示的回执不能单独证明业务持久化。

Linux 上完成单窗口 CLI、MCP 和独立双 GTK 应用测试。故意等待一个不会出现的提示时，应用已写入，客户端返回等待超时，旧帧再次派发被拒绝。测试另查真实票号与文件行数，只有一条记录。Mac arm64 的 CLI 通过局域网邀请操作 Linux GTK 窗口，用 SSH 启动客户端并从标准输入传入一次性邀请。应用故意延迟 450 毫秒，观察至复核结束为 936 毫秒。Windows x64 程序使用 Wine 在 Linux 下执行同样的测试，耗时 776 毫秒。均只提交一次。这是两次功能测试，不能用来比较系统性能。未在 Windows 实机上复验。现有桌面安装未替换。

## 复现

需要可用的 Chrome、Xvfb、ffmpeg、xdotool、uv、Rust 工具链和配置好的 SSH 别名 `bw`。模型服务在 BW 的回环地址端口 8103，模型名为 `coder390`。每次输出路径在日志中，CSV、原始结果、截图和脚本校验值保存在对应目录。

```bash
cargo test --locked -p pilot-web
cargo clippy --locked -p pilot-web --all-targets -- -D warnings
bash tests/office/match.sh --prepare
PYTHONPATH=scripts:src:tests/web:tests/office:target/freefall-upstream/src \
  target/ff-env/bin/python -m unittest discover -s tests/web -p 'test*.py'
bash tests/office/match.sh --late-edit
MINI_SEEDS='31937 60251' bash tests/office/match.sh --miniwob
MINI_SEEDS='41879 73013' bash tests/office/match.sh --miniwob
for suite in holdout field sites; do
  MATCH_BATCH=4 bash tests/office/match.sh --"$suite"
done
```

对同一版本的三个网页输出目录运行 `python3 tests/web/recovery_report.py SITES FIELD HOLDOUT` 可以复核成功率、共同成功任务的中位耗时和误报。对两组 MiniWoB++ 输出目录单独运行同一命令。工具检查脚本校验值、任务、目标与原始终态。上述对比结束后，启动脚本增加了对 BW 模型服务的连接检查，只有开始任务前才会重试建立隧道。证据包保留对比时使用的脚本。
