# DesktopPilot 实时音视频控制实验

2026-12-23 · 开发预览 · [逐次记录](omni-control.jsonl) · [Rust 调度器](pilot-agent.md) · [无音频视觉决策对比](vision-compare.md)

## 模型选择

- [MiniCPM-o 4.5](https://huggingface.co/openbmb/MiniCPM-o-4_5) 支持双工音视频输入，在 BW 上启用视觉与音频，直接读取模型文字输出。
- [Realtime-Venus-Omni](https://huggingface.co/inclusionAI/Realtime-Venus) 也使用 MiniCPM-o 4.5 架构。已从 ModelScope 下载 Omni 权重并实测。官方另提供[异步委派框架](https://github.com/inclusionAI/Realtime-Venus/blob/main/harness/README.md)，此次保留 DesktopPilot 的动作校验和调度，未测试官方委派链路。
- [Sage-Interaction](https://github.com/InternLM/Sage-Interaction) 也支持双工交互与异步任务，有[开放权重](https://huggingface.co/internlm/Sage-Interaction)。本轮仅调研。
- [OpenSkydive Omni 3B LoRA](https://huggingface.co/rui232/openskydive-omni-3b-lora-v2) 可用截图和语音生成桌面动作，适合作为逐步推理对照。尚未验证持续双工接入。

## 方法与结果

Linux Xvfb 内运行真实 GTK 窗口，每秒向 BW 经 SSH 发送一帧 PNG 与一秒 16 kHz 单声道 PCM16。FFmpeg flite 合成英语问题，按语音时长实时送入。四组静态任务交叉改变红绿按钮的位置与语音指定的颜色，两组动态任务在第一个音频块结束后交换颜色，要求按新位置选择绿色。模型只看到画面、听到音频和共用指令。模型回合结束且答案符合 A 或 B 的格式后，适配器提出 invoke 请求。Rust 校验观察序号、动作和控件范围。成功须同时收到界面确认和唯一正确的 GTK 回调。

| 模型 | 条件 | 成功 | 决策 P50 | 回执 P50 |
|---|---|---:|---:|---:|
| mini | 保留历史画面 | 5/6 | 1007 | 4428 |
| mini | 保留历史画面复测 | 5/6 | 1005 | 4412 |
| venus | 保留历史画面 | 6/6 | 1987.5 | 5411 |
| mini | 刷新 | 6/6 | 1090 | 4534 |
| venus | 刷新 | 6/6 | 1942 | 5393 |
| mini | 刷新，串行复测 | 6/6 | 967 | 4409 |
| venus | 刷新，串行复测 | 6/6 | 1897 | 5398 |
| mini | 刷新，显式结束语音 | 6/6 | 361 | 3848.5 |

另测了按键松开即可确定语音结束的情况。使用 `--flush` 在最后一块音频到齐时立即补零并取新画面，后续静音块也可立即处理。固定位长的语音文件提供结束信号，开放麦克风需另外计入停顿检测时间。该组只跑一轮，同时调整了取帧时机，不能单独归因于补零。

表中 P50 单位为毫秒，按成功样本统计。决策从合成语音结束到适配器向 Rust 发出建议。回执从开始送流到 Rust 返回核验结果，含 3305 或 3395 毫秒语音。模型加载与会话初始化在计时前完成。JSONL 中 sent 是应用回调记录，失败时 receipt_ms 包含等待超时。chunk_ms 只计 BW 正常分块的预填充与生成，排除网络和刷新重放。两次刷新实验的第一轮存在 GPU 使用重叠，最终一轮让两个模型依次运行。样本少且重复使用，只做功能回归。

每题先清空底层音频缓存，再初始化双工会话。最初只调用 prepare 的探索轮次无法确保题间独立，已排除。清缓存后 MiniCPM-o 两次均在同一换色题误点。启用 --refresh 后，将画面缩到 48×32，若相邻帧 RGB 绝对差转灰度后至少 32 的像素超过 10%，清空旧图像上下文，仅重放已收到的语音，忽略重放输出。最多重放四秒、每题重置一次，超限停止。该阈值只在此测试窗口验证。

这是合成语音、每秒一帧、最多八个音频块的短任务。未测试真人麦克风、语音打断、长会话、自由坐标决策或复杂桌面任务。仅输出文字，关闭语音合成，避免加载声码器。没有对外开放服务或替换正式应用。

## 复现

先按 [本地测试说明](pilot-agent.md#复测) 安装依赖，FFmpeg 需包含 flite。配置 SSH 主机 bw。BW 使用 ~/desktop-pilot-live/mini-venv，Python 3.10、torch 2.13.0+cu130、transformers 4.51.0、accelerate 1.14.0、Pillow 11.3.0、librosa 0.11.0、numpy 2.2.6 和 PyYAML 6.0.3。使用 GPU 0，加载后每款模型约占 17 GiB 显存，另留推理余量。检查模型仓库的自定义 Python 代码后再运行，加载时启用 trust_remote_code。

BW 上 MiniCPM-o 权重目录为 /data/models/MiniCPM-o-4_5。Venus 使用以下下载范围。

```sh
modelscope download --model inclusionAI/Realtime-Venus --include "Realtime-Venus-Omni/*" "config.yaml" --local_dir /data/models/Realtime-Venus
```

从 Linux 仓库根目录执行。每次运行独立加载一个模型，去掉 --refresh 可做对照。任一题失败时脚本返回非零退出码。

```sh
ssh bw 'mkdir -p ~/desktop-pilot-live/agent-av'
scp scripts/vision/mini_duplex.py bw:desktop-pilot-live/agent-av/
scripts/test-agent-duplex.sh mini --refresh
scripts/test-agent-duplex.sh venus --refresh
scripts/test-agent-duplex.sh mini --refresh --flush
```

## 模型直接选择下一步动作

用 `scripts/test-agent-omni-action.sh mini` 运行。依赖与 BW 安装方式同上，需同步本版 mini_duplex.py。每轮打开独立的 GTK 窗口，随机生成六位票号。两轮输入框为空，一轮预先填好。三轮都使用相同的语音目标和提示词。模型仅收到音频和窗口 PNG，测试器不向模型提供控件树、随机号、预填标记或下一步答案。提示词明确规定了空框与已填写时应采取的操作，任务范围仅限这个表单。

模型产生 `TYPE 票号`、`CLICK Verify` 或停止。解析器只将完整命令映射到获准控件，六位数字中可有空格。pilot-agent 校验文本来源与权限，执行后重新观察。输入后同一推理会话会再次收到原语音和新画面，重放语音无需等待自然播放时间。若模型不再给指令，测试器不会代为点击。点击后只核验回执。验收要求界面显示 Verified、应用写入正确票号回执、只提交一次、实际写操作顺序符合初始状态。

[各轮原始命令与回执统计](omni-action.jsonl)仅含合成任务数据。elapsed 是 Rust 调度器计时，单位毫秒，包括语音任务和界面回执，排除加载模型、打开窗口和启动应用。ms 是适配器开始决策至模型给出完整命令的累计时间，各轮是否含提示词初始化有变化。前两轮探索中解析器拒绝了带空格的票号，短追问也出现空回复。改为重复原语音后测试两种会话策略，再尝试批量预填系统提示词。批量预填仅针对当前 MiniCPM-o 4.5 的逐词前缀实现，模型升级时需再次验证。

| 策略 | 空框两次完成时间 | 预填完成时间 | 成功 |
|---|---|---|---|
| 每步重置并重放语音 | 12.050、10.101 秒 | 6.025 秒 | 3/3 |
| 保持会话并重放语音 | 8.649、8.015 秒 | 6.068 秒 | 3/3 |
| 保持会话并批量预填提示词 | 6.186、5.166 秒 | 3.873 秒 | 3/3 |

部分实验在同一 GPU 上有重叠，顺序固定，票号随机变化。表格记录实测耗时，小样本不足以估计长期成功率或优化幅度。本轮没有操作微信，也没有开放自由桌面输入。
