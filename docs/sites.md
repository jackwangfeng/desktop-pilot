# 公开网页对照实验

以下为早期批量指令版本的记录。当前命令使用流式执行和独立计时，见[最新结果与复现说明](field.md)。

本地 12 组只覆盖 3 套页面模板，且中途改过提示词。把它们用作回归用例。不能用本地的 11/12 对 4/12 估计陌生网站的成功率。

## 复现

沿用 [Chrome 网页测试环境](web.md)，并安装 Python websockets（实测 15.0.1，Freefall 环境已包含）。在 Linux 上运行以下命令。

```sh
tests/office/match.sh --sites
tests/office/match.sh --holdout
```

第一条覆盖八个公开网站，第二条是四个额外的网站。两组现在都已用于开发。测试前检查过页面是否能打开和可用于判分的字段，没有用模型试做后挑选结果。任务与判分见 tests/web/sites.py。每轮执行前记录脚本与二进制哈希，结束后校验。运行目录下有 results.csv、日志和每次尝试的截图、视频及 result.json。

两边共用 BW 的 coder390、临时 Chrome 用户目录机制、1024×768 Xvfb 和 Rust MCP 输入执行器。每次单独开页面，完成加载准备后使用 Chrome DevTools 将目标页切到离线模式。页面内的 JavaScript 继续运行。只用公开内容和合成输入，勿在登录会话或敏感页面上使用。模型会收到页面截图与可见控件数据。独立浏览器的载入速度和广告会改变像素及实际先后顺序。回归轮和新增网站轮并行启动浏览器，用文件锁串行执行操作。

双方从同一提取逻辑获取基于 DOM 的可见控件表，包含名称、值、角色和位置。Freefall 采用上游 Brain、LocalDecider、SafetyGate 及 ElementTable，保留其流式命令。DesktopPilot 批量解析指令。两边通过鼠标键盘操作，表内目标会重新检查。没有向模型提供判分表达式。该适配没有原生 Freefall Drive 的完整焦点追踪，按回车仍可能被安全门阻止。

## 实测记录

| 批次 | DesktopPilot | Freefall | 说明 |
|---|---:|---:|---|
| 八站初测 | 3/8 | 3/8 | 原判分有误，保留原始分数供审计 |
| 八站回归 | 7/8 | 7/8 | 修复判分并调整执行器后，两边均正常结束 |
| 四个新增站首测 | 2/4 | 3/4 | 与八站回归使用相同的决策脚本 |
| 四站修复后重测 | 3/4 | 2/4 | 已见过任务，Wolfram 两边首屏控件不同 |

八站含 Calculator.net、UnitConverters、Wikipedia、timeanddate、RapidTables、OpenStreetMap、Python 文档和 W3Schools。初测将网址参数变化视为失败，也可能取到隐藏的同名字段。修复后检查来源、路径和可见搜索框，双方的控件点击都加了局部像素检查及过期帧复核。DesktopPilot 支持省略编号井号并在控件过期时重新观察。共同通过的七项按首次检测到正确状态计，DesktopPilot 五项更早，Freefall 在长度换算和日期输入上更早。地图最终截图均可见 Lisbon，欢迎面板已消失，但页面文本检测未通过，仍按双方失败记录。

新增站首测中，CalculatorSoup 双方均完成加法，Freefall 更早。WolframAlpha 均填入查询词，DesktopPilot 更早。GeoGebra 都没有打开设置。Metric Conversions 中 DesktopPilot 把 10 追加在默认值后，Freefall 全选后替换正确，随后的回车被安全门拦截。复测前为 DesktopPilot 实现按编号整栏替换、核对焦点，并为双方修正数字框角色。复测时双方长度换算正确，Freefall 在 WolframAlpha 遇到过期帧停下。不能把两次最优结果拼成一轮。

verified 以最后页面状态为准，status 单独记录控制器是否正常结束。first_correct_sample_ms 从开始操作计至某次操作后首次检查为真，仅在最终正确时报告。controller_ms 计至控制器返回，排除加载和最终核验。different_pixels_pct 与 same_controls 用于检查两次首屏差异。实验只覆盖页面内交互，每项每轮各一次，没有覆盖联网搜索、跨页导航、登录和长流程。
