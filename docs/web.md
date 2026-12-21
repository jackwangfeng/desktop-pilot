# Chrome 网页操作对照

Linux 下安装 Google Chrome、Xvfb、xauth、xdotool、FFmpeg、Tesseract 英文数据、Rust、uv 和 Git。需要能通过 SSH 别名 `bw` 访问远端回环地址 8103 上的 coder390。沿用 [Freefall 配置](freefall-match.md)，每次测试都会启动临时 Chrome 配置和独立 Xvfb。

```bash
tests/office/match.sh --web 17 64 31 82
tests/office/match.sh --selenium
```

第一条只操作本机 HTTP 测试页。第二条访问 [Selenium Web form](https://www.selenium.dev/selenium/web/web-form.html)，只允许点击两个文本区域并输入 Cedar、Maple，禁止按键和提交。固定 1024×768 布局，页面变化可能使点击范围或 OCR 核验失效。双方把截图发给 BW。只在隔离测试环境中使用。测试脚本打印输出目录，含 results.csv、逐步截图、日志和 web.mp4。

## 判分和时间

双方使用 BW GPU 3 的 coder390、相同任务和初始像素、同一套 Rust MCP 输入后端。Freefall 使用上游 Brain、LocalDecider 和 SafetyGate，适配器未提供原生辅助功能信息。DesktopPilot 从 PNG 的对比边缘寻找矩形并编号，27B 按编号组成一批动作，解析后逐步执行。Freefall 收到 JPEG，可流式下发指令。两边均无 DOM、选择器或答案输入。矩形定位不覆盖所有网页控件。若无控件则停止，是否成功由独立检查决定。

本机页面只在收到一次完全正确的请求时通过。correct_post_ms 从控制器开始计时至服务器收到正确数据。公开页面对最后截图的两个输入区域做 OCR，controller_ms 计至控制器返回，排除浏览器启动、页面加载和最终 OCR。两种时间不可混用。score.py 校验每对原始首帧哈希、任务、记录的收件内容或 OCR 结果。可在同一批结果上重跑 `python3 tests/web/score.py 目录`。

## 实测

Chrome 144。第一批种子 17、64，DesktopPilot 5/6，Freefall 2/6。随后调整比较任务提示，加入候选项输出，并在等待后刷新 Freefall 截图。第二批种子 31、82，DesktopPilot 6/6，Freefall 2/6。两批汇总属于开发记录。单独的种子 11 调试和公开页加载前的白屏试跑未计入。最终代码重跑使用更新后的提示。

| 本机任务 | DesktopPilot | Freefall |
|---|---:|---:|
| 同色背包比价 | 3/4 | 3/4 |
| 保存访客草稿 | 4/4 | 0/4 |
| 选日期和时段 | 4/4 | 1/4 |

DesktopPilot 在 64 号样本选了 92 美元的款式，正确价格为 58 美元。Freefall 四次填表因无法确认输入焦点而停止，三次预约只选日期就报告完成，一次商品点击未命中。共同成功的三组按服务器时间依次为商品 17 的 500/764 ms、商品 31 的 660/714 ms 和预约 31 的 1656/1359 ms，斜线左侧为 DesktopPilot。

公开页两轮都通过。DesktopPilot 用时 1614、1469 ms，Freefall 为 1415、1350 ms。两轮 DesktopPilot 都额外请求模型确认一次，Freefall 在同一轮里报告完成。样本少，公开页均先跑 DesktopPilot。结果只反映这套适配环境。
