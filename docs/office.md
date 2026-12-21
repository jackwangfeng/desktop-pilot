# 跨应用自主操作实测

## 如何运行

Linux x64 需要 uv、Python 3.11 或以上、LibreOffice Calc 和 Writer、Xvfb、xauth、xdotool、xprop、OpenSSH 与 Liberation 字体。源码目录另需 Rust。配置 SSH 别名 bw，确保可非交互登录，远端 Python 3 可访问回环地址 8103 端口上已有的 coder390 图文服务。服务需支持 structured_outputs.regex。程序不会启动或修改远端模型服务。

```bash
./scripts/office.sh --seed 87
./scripts/office.sh --seed 42 --interrupt
./scripts/office.sh --reverse --seed 19
./scripts/office.sh --reverse --seed 23 --interrupt
./scripts/office.sh --seed 71 --goal 'In Calc find the product with the highest Units. Replace the draft in Writer with that product name only and save it. Leave Calc untouched.' --expect Display
```

每次新建独立虚拟显示器和两份样本文档。默认只允许编辑 Writer，反向测试只允许编辑 Calc。可使用自定义目标，限制在当前两个样本窗口内。自定义任务可通过 --expect 指定期望的 Writer 正文或 Calc B2 文本，该参数只传给本地校验器。不提供时只记录执行情况。日志、截图、初始 XLSX 和 RTF 及最终 ODS 和 ODT 都在终端打印的 target/office.* 中。

## 实测

BW GPU 3 的 coder390 每轮收到当前测试窗口完整的 1024 × 768 PNG、目标及动作记录。模型从画面读取内容，切换时用短备注记住来源数据。截图和目标经 SSH 发往 BW，请只用测试资料。Linux Rust MCP 服务只绑定启动时创建的两个窗口，检查窗口标识、标题和最近帧。输入前还会检查焦点，键盘操作允许少量光标闪烁差异。只能输入有限英文字符、数字、标点和白名单快捷键。自定义任务不会自动打开其他应用。模型不能运行 shell。

| 种子 | 目标 | 已保存结果 | 中途抢焦点 | 操作用时 |
|---|---|---|---|---:|
| 87 | 从 Calc 查 Motor 数量，替换 Writer 草稿 | 463 | 否 | 2.222 秒 |
| 42 | 从 Calc 查 Relay 数量，替换 Writer 草稿 | 224 | 是 | 5.311 秒 |
| 19 | 从 Writer 读订单号，填入 Calc B2 | PO5277 | 否 | 5.112 秒 |
| 23 | 从 Writer 读订单号，填入 Calc B2 | PO5380 | 是 | 6.361 秒 |
| 71 | 新指令，比较数量并写入产品名 | Display | 否 | 2.145 秒 |

最后一项的 Display 数量为 961，是五项中的最大值。上述五次均从磁盘核验目标字段，并逐字节核验来源文件未变。两次干扰均在首次写入前改变焦点，确认服务返回 focus_lost 后由模型重新获取焦点。计时从首次观察前到模型返回完成，含 SSH 连接、模型和 MCP 往返，排除生成文档、启动 Office、关闭程序和事后核验。样本少且针对前四个任务调过提示词。中间版本出现过重复数字丢失、焦点丢失、错误参数、两个窗口之间循环和超出步数，表中只报告最终复测，不能推算陌生任务成功率。

## 实现和限制

scripts/desktop_agent.py 负责循环，src/vision/office.rs 和 src/backend/x11.rs 处理窗口与输入。测试入口 tests/office/run.py 生成样本和核验结果。每轮按当前窗口可写权限约束动作。最多 18 轮决策，超时 75 秒。连续截图采集与提前推理仍保留在原有固定工作流中。本报告使用逐步截图。新增的 [--video 选项](video.md) 可开启持续视频推理。Windows 二进制只支持原有演示。未测试原生 Windows 跨应用、任意软件或中文输入。

[OpenAI 对 Skydive 的评测](https://openai.com/index/meet-skydive/)分别测量视觉反应时间与 OSWorld 2.1 的完成时间和准确率。本报告只测两个应用中限定任务的完成时间，未运行同一评测，也没有直接测试 ChatGPT Computer Use 或 Skydive。
