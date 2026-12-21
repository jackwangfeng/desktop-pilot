# BW 实时视觉会话

在 Linux 本机配置好 [Office 测试环境](office.md) 和免交互 SSH 别名 `bw`。本机需要 Python 3.11+，录屏需要 FFmpeg。BW 需要 Python 3.10+、Pillow、带 libx264 的 FFmpeg，以及 GPU 3 上已有的 `coder390` 多模态服务（127.0.0.1:8103）。每次启动会通过 SSH 在 BW 上运行一个独立进程，代码从本机加载。无需新增网络端口、写入远端脚本或重启模型。

```sh
RECORD=1 ./scripts/office.sh --live --reverse --seed 19
./scripts/office.sh --live --seed 87
./scripts/office.sh --live --seed 42 --interrupt
BW_LIVE=1 ./scripts/test-video.sh
SEED=23 BW_LIVE=1 ./scripts/test-video.sh
```

脚本输出本地结果目录。`live.json` 记录采集、传输和推理时间，`result.json` 记录动作与文件校验，`temporal.json` 记录时序测试。只捕获专用 Xvfb，实际发给 BW 的数据包含桌面缩略图、当前窗口原图、任务和动作历史。请使用测试数据。

## 工作流程

1. 本地以约 12 fps 采集，约 6 fps 采样上传。384×288 缩略图发生变化时发送完整 PNG，重复时只发序号和时间。
2. BW 保存最近两秒内至多 12 帧。至少积累四帧后，画面变化才触发推理。通常等待变化稳定 250 ms，连续变化时约每 1.1 秒触发。服务将采样序列按 2 fps 封装为 H.264 MP4，避免模型端再次大量抽帧。真实时间以消息时间戳为准，不能根据 MP4 播放速度推断。
3. BW 持续接收新帧，编码并分析最近片段，主动推送事件。同一会话内模型请求串行，动作请求优先，已开始的推理会运行到结束。多个会话没有全局调度，建议逐个运行。
4. Office 决策使用当前窗口的清晰 PNG。只在最新事件与窗口匹配、未早于最近的焦点切换且帧龄小于 1.6 秒时附带标签。标签只提供上下文，动作由本地工具校验执行。

## 其他客户端

运行 `python3 scripts/bw_session.py`，保持 stdin 和 stdout 双向打开。每行一条 JSON，持续消费输出。以下是请求格式，需将占位内容换成实际 Base64 数据。

```jsonl
{"op":"start","prompt":"Name the current color.","grammar":"RED|BLUE"}
{"op":"frame","seq":1,"at":0,"png":"<384x288 PNG Base64>"}
{"op":"frame","seq":2,"at":167}
{"op":"frame","seq":3,"at":334}
{"op":"frame","seq":4,"at":501}
{"op":"ask","id":1,"prompt":"Read the number.","png":"<PNG Base64>"}
{"op":"stop"}
```

启动后 10 秒内发送 start，收到 ready 再送帧。seq 递增，at 为采集端相对毫秒，省略 png 表示沿用上一帧。event 返回 text、片段范围 first/last、时间戳和推理返回时最新序号 newest。ask 可单独发送，result 按 id 配对。grammar 为可选正则，观察与问答输出上限分别为 32 和 64 tokens。每行上限 5 MiB。等到需要的结果再发 stop，断开、停止或 30 秒无输入结束会话。非法输入或推理失败会终止会话。

## 实测记录

| 测试 | 保存并校验的内容 | Agent 用时 |
| --- | --- | ---: |
| seed 87 | 从 Calc 读取 Motor 数量，在 Writer 保存 463 | 2.885 秒 |
| seed 19 | 从 Writer 读取 PO5277，在 Calc B2 保存 | 5.082 秒 |
| seed 42 | 注入焦点丢失，恢复后在 Writer 保存 224 | 4.165 秒 |

计时覆盖 Agent 会话启动到报告完成，排除生成测试文件、启动 Office 和事后校验。三次运行共 69 次背景采样，上传 29 张缩略图，另有 16 次原图决策。9 个后台事件从片段末帧采集到客户端收到结果耗时 416–572 ms，中位数 469 ms。这个指标不含等待画面稳定的时间。9 次推理返回时 BW 均已接收更新的帧。16 次决策中有 2 次附带了后台事件。

两组颜色正反顺序测试均以黑屏结束，最终判断 4/4 正确。测试强制二选颜色格式，画面尚未完整时中间事件可能猜错。当前模型逐段重新推理，未复用跨片段视觉缓存。尚未证明比单截图操作更快。Linux Xvfb 以外的桌面采集尚未接入此模式。
