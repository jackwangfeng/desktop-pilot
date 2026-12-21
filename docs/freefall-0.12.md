# 2026-12-21 网页 AI 操作复测

Chrome 144、Xvfb 1024 × 768、BW 的 Qwen3.8-27B-Coder390-BF16。沿用[上次公开网页方案](field.md)及上游 Freefall 67d3757。双方共用可见控件提取、Rust MCP 键鼠执行器和原始首帧采集方法。网页加载后禁网。按页面终态评分，保留全部失败。[逐项 CSV](freefall-0.12.csv)

| 口径 | DesktopPilot 通过 | Freefall Brain 通过 | 共同成功 | DesktopPilot 先达标 | 两边稳定达标中位数 |
|---|---:|---:|---:|---:|---:|
| 20 站含 8 次反序启动复测 | 26/28 | 21/28 | 21 | 19 | 737 / 961 ms |
| 每站仅第一轮 | 18/20 | 16/20 | 16 | 15 | 697 / 921 ms |
| 原始首帧和控件相同 | 10/12 | 8/12 | 8 | 7 | 677 / 977 ms |

三个口径包含重叠任务。公开网页的 21 对共同成功样本中，逐对计算 1 − DesktopPilot 耗时 / Freefall 耗时，再取中位数为 25.3%。首条动作尝试的中位时间为 453 / 675 ms，动作处理累计中位时间为 322 / 359 ms，控制器结束为 794 / 1302 ms。动作处理累计时长的逐对降幅中位数只有 3.5%。生成和执行可以重叠，控制器退出后页面也可能继续更新，三项不能相加。没有测远控传输或新版单窗口邀请。

- Freefall 在 Bing 首轮和时间表单首轮分别早 137 和 32 ms 达标。IANA 两轮与英里换算一次虽被安全门拦停，最终正确，均计通过。
- 双方在 GeoGebra 都报告完成，终态没有设置面板。Calculator.net 上 DesktopPilot 遇到目标和评分上下文变化，Freefall 超时。另有 Freefall 任务遇到输入目标变化、画面过期、回车被安全门拦截。安全停止不等同于识别错误。
- MiniWoB++ 上游 b128d84 的六类任务，种子 31937 和 60251，分别通过 10/12 和 3/12。Freefall 有四次安全拒绝。DesktopPilot 的两项失败为顺序点击错误和搜索重复点击至轮数上限。DesktopPilot 能查询回合结束标志，双方只有三对共同成功，未合并计时。

本次网页控制器和上次一样使用 scripts/web_stream.py，保留不同提示词、截图压缩、输入替换和安全策略。没有测 Freefall 原生 Drive。与上次 27/28 和 21/28 相比，DesktopPilot 少通过一次。两次共同成功样本有变化，不据此推出版本性能提升。所有网页均为开发回归，MiniWoB++ 只更换实例。

对四个公开网页运行目录和一个 MiniWoB++ 目录重算基础统计，执行以下命令。

```sh
target/ff-env/bin/python tests/web/compare_runs.py out \
  --public target/match.hVIwoF --public target/match.hoItkY \
  --public target/match.WDugOU --public target/match.iXlNMv --mini target/match.gtxfJU
```
