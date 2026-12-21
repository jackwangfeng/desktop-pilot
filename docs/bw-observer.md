# GPU 0 增量视觉观察器

BW 已安装两套独立的 Transformers 环境，共用现有 ~/swift-env 的 CUDA 依赖。每个进程只使用 GPU 0，通过仅当前用户可访问的 Unix socket 提供单会话服务。两者合计占用约 34.5 GiB 显存。空闲一小时自动退出。下次使用 --observer 时会检查服务、按需启动并预热，不需要重启 GPU 3 的模型。

## 本机运行

使用 [Office 环境](office.md)，另需 SSH 别名 bw、BW 上的 OpenBSD nc 和已部署的模型。只在 Linux 的独立 Xvfb 里验证过。

```sh
RECORD=1 scripts/office.sh --observer joy --reverse --seed 19
RECORD=1 scripts/office.sh --observer mini --reverse --seed 19
RECORD=1 scripts/office.sh --observer joy --seed 42 --interrupt
```

观察端每秒采集约 12 帧，跳过未变化的缩略图。每次只处理最新可用的 384×288 PNG。GPU 0 为新帧计算视觉嵌入并追加到语言模型 KV 缓存，提问后裁去问题对应的缓存。每 12 张变化帧清空一次历史，断开连接即清空会话。observer.json 中 before 和 after 是处理该帧前后的视觉上下文长度。reset 表示超过窗口后的重置。

两套模型共用自写的 Transformers 推理流程，只比较选项 A、B、C 的首个 token 得分。Office 选项对应 Calc、Writer、其他。实际操作仍由 GPU 3 的 coder390 读取当前高清截图并决定。新鲜且与窗口匹配的标签可进入动作提示。未接入 JoyAI 官方 AdaCodec、主动发言或委派机制，也未开启 MiniCPM 的语音双工。每个变化帧独立编码，历史帧的语言模型 KV 会保留。对话和长视频记忆未测试。

## 实测

相同 16 张 Office 窗口截图回放两轮，均先预热，按任务重置缓存。两轮都是 JoyAI 16/16，MiniCPM-o 14/16。两条顺序相反、结尾全黑的三帧序列均为 2/2，只有最后一帧提问。回放往返时间从已编码请求发送到结果收到，第一轮中位数分别为 99.9 和 86.4 ms，第二轮为 117.0 和 92.3 ms。相同截图重复测量，样本量有限。

| 实操 | 采集到标签中位数 | 使用标签的决策 | Agent 用时 | 校验 |
| --- | ---: | ---: | ---: | --- |
| JoyAI，seed 19 | 136.5 ms | 3/6 | 4.747 秒 | Calc B2 为 PO5277 |
| MiniCPM-o，seed 19 | 130 ms | 4/6 | 4.629 秒 | Calc B2 为 PO5277 |
| JoyAI，seed 42 | 132.0 ms | 2/6 | 3.418 秒 | 焦点丢失后重新写入 224 |

计时不包含启动 Office、预热模型和事后文件校验。窗口标签比完整视频片段任务简单，不能直接换算为操作加速倍数。

## 回放与部署

在解压后的项目根目录完成一次 Office 测试以创建 Python 环境，随后可使用包内固定样本。

```sh
scripts/vision/connect.sh joy
scripts/vision/connect.sh mini
PYTHONPATH=scripts target/sdk/bin/python scripts/vision/bench.py evidence/input/{19,87,42}
```

在 BW 重建运行目录时，复制 scripts/vision 下的 worker.py、setup.sh、start.sh 到 ~/desktop-pilot-live，然后在该目录运行 bash setup.sh。脚本针对 BW 的 Python 3.10、~/swift-env 和 ~/.local/bin/uv。模型目录为 /data/models/JoyAI-VL-Interaction 和 /data/models/MiniCPM-o-4_5。MiniCPM 需要执行已校验的本地模型代码。日志位于同一运行目录下的 joy.log 和 mini.log。测试未修改共享 Python 环境。
