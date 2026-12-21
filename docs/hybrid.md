# DesktopPilot Hybrid 0.3

Mac 应用使用 Swift 和 VideoToolbox。原版 DesktopPilot.app 保持原样。新版安装、窗口权限和 SSH 连接见 [Mac 说明](mac-live.md)。新应用单独授权后才能捕获外部窗口。Linux 查看器使用 Tk、Pillow 和可选的 PyAV。未安装 PyAV 时保持 PNG 模式。可使用系统 python3-av，或在 Linux 项目目录运行以下命令。

```bash
uv venv --system-site-packages --python /usr/bin/python3 target/live-env
uv pip install --python target/live-env/bin/python 'av>=11,<18'
scripts/mac-live.sh user@host
```

F1 适应窗口，F2 按传来的原始像素显示，F3 放大两倍，按住左键拖动平移。Mac 外部窗口当前按屏幕逻辑点采集，1:1 指传输图像像素，并不等于 Retina 的全部物理像素。阅读代码时可以追加 `--lossless` 始终使用 PNG。MCP 默认只请求无损图像。

## 自动选择

- 仅在查看器声明支持时启用视频。按 32×32 像素分块，每块至少 24 个像素发生变化才算活跃。活跃块占比至少 30% 且总变化像素至少 2%，视为一次大范围变化。
- 连续两次大范围变化且采样间隔不超过 600 ms，开始视频预览。进入时若像素变化率达到 55%，优先 HEVC，否则优先 H.264。流内沿用同一个编码器，单次弹窗一般不会触发视频。阈值为工程初值。
- 画面静止或变化低于阈值，下一次观察立即用整张 PNG 重建，随后继续小矩形差分。图像经 SHA-256 校验。预览期间禁用目标操作和 AI 新决策，远端不签发可执行的预览凭证。
- 硬件不可用、尺寸为奇数或未协商视频时使用 PNG。客户端解码异常会请求全量重同步并关闭本次会话的视频。上限 1600×1200。动态预览按最多 30 次/秒请求，实际速率受采集、控件查询和网络延迟限制。

## 测试

在 Apple Silicon Mac 生成 1000×680 的 36 帧合成图像。涵盖静止、打字、滚动代码、停滚光标闪烁和渐变运动。用相同 Swift LiveSession、私有套接字、SSH 转发和 Linux 查看器解码器运行两次。混合模式观察响应 2,560,069 字节，纯 PNG 差分 10,478,115 字节，包含停滚补帧，未计 SSH 包头及请求。两个停顿的首帧均与独立无损参考图像的 RGB 摘要相同。结果只说明该合成序列的表现，未测真实 IDE 或 RustDesk。录像按演示节奏播放，文字清晰度请看 PNG。

Mac 上在仓库根目录运行以下命令。测试程序不读取用户屏幕，第二个程序运行两分钟。

```bash
cargo build --locked -p pilot-core --release --target-dir target
swiftc -O -parse-as-library -import-objc-header live-core/include/pilot.h tests/remote/ScrollTest.swift macos/{Core,Delta,HardwareVideo}.swift target/release/libpilot_core.a -o /tmp/pilot-scroll
/tmp/pilot-scroll > /tmp/scroll.jsonl
swiftc -O -D LIVE_TEST -parse-as-library -import-objc-header live-core/include/pilot.h tests/remote/ScrollTest.swift macos/{Core,Delta,HardwareVideo,Session,Socket}.swift target/release/libpilot_core.a -o /tmp/pilot-stream
dir=$(mktemp -d /tmp/pilot.XXXXXXXX)
echo "$dir/live.sock"
/tmp/pilot-stream "$dir/live.sock"
```

将 scroll.jsonl 复制到客户端，按照 Mac 文档将输出的远端套接字通过 SSH -L 转发到私有目录，再在新会话上依次执行以下命令。

```bash
export PYTHONPATH=scripts
target/live-env/bin/python tests/remote/check_hybrid.py target < scroll.jsonl
target/live-env/bin/python tests/remote/check_stream.py "$LOCAL_SOCKET" target/session.json < scroll.jsonl
```
