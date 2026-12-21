# DesktopPilot Live

在 Linux X11 上观看单个远端窗口，点击真实控件、填写文本或交给视觉模型。画面使用 XComposite，控件使用 AT-SPI，传输走私有 Unix 套接字。无需 VNC 或 RustDesk。

## 启动演示

从项目根目录运行 `scripts/live-demo.sh --bw`。测试窗口在独立的 Xvfb 内运行，查看器显示在本机。点击输入框后在底栏输入，按回车提交。F8 将当前窗口截图、控件、任务和最近的 AI 动作发给 BW 的 coder390。按 Esc 取回控制，已发出的远端动作无法撤销，尚未发送的旧决策会被丢弃。再次按 F8 从当前画面继续。

- 只体验人工操作可运行 `scripts/live-demo.sh`。使用自有兼容服务可运行 `scripts/live-demo.sh --port 8103`，端口绑定到本机。
- 依赖系统 Python 3.11+、Tk、Pillow 与 ImageTk、httpx、PyGObject、GTK 3、AT-SPI 2、libX11、libXcomposite、xdotool、xvfb-run、xauth 和 dbus-run-session。libXdamage 可选。自动录屏还需 ffmpeg。--bw 需要已有的 SSH 别名 bw 和对端回环端口 8103。
- `scripts/workflow.sh live` 自动跑接管、手动输入、移动窗口和 AI 重新接手。脚本通过 xdotool 模拟人工按键。使用隔离的双 Xvfb，结果目录含 demo.mp4 和 result.json。
- `scripts/workflow.sh live-mcp` 验证 MCP 客户端的图片、控件、写入和旧帧拒绝，需要项目原有 uv、Rust 及测试环境。
- `TEST_XVFB_DELTA=1 PYTHONPATH=scripts xvfb-run -a python3 -m unittest discover -s tests/remote` 运行协议、窗口、差分和决策测试。

## 接真实窗口

按[远端控件说明](remote-controls.md)选择授权窗口并建立 SSH 套接字转发。远端启动 remote_controls.py 时额外传入 `--live`，并部署同目录下的 live_channel.py、window_delta.py。默认只读，只有明确追加 `--allow-actions` 才能写入。画面可能包括敏感数据，密码控件过滤不遮挡像素。只连接自己的可信窗口和可信客户端。

本地二选一，每次连接只服务一个客户端。

- 在查看器中运行 `python3 scripts/pilot_live.py /path/to/controls.sock --port 8103 --goal "具体任务，明确写出允许点击的按钮名"`。未提供模型端口和任务时仅人工操作。
- 在 MCP 中启动 `target/ff-env/bin/python scripts/control_client.py /path/to/controls.sock --live`。remote_observe 返回同一观察的 JSON 和 PNG，remote_act 使用 frame 和 control_id。此模式由 MCP 调用方管控授权，没有查看器的 Esc 接管。

## 数据路径和边界

首次传整窗 PNG，后续对比像素，变化很小时传无损矩形，密集变化可回退整窗。相同帧只发状态、序号和摘要。客户端按基准序号重建和校验，缺帧或校验失败会请求整窗。启用 XDamage 时静止窗口复用缓存，发生变化后仍需读取整窗。窗口移动且内容不变时仅更新元数据。控件表有变化时整表刷新。

截图前后各读一次控件表，两次一致才关联到同一个动作凭证。动作前强制刷新像素，再核对窗口和控件。此校验不提供原子事务。动画或光标闪烁可能使操作失效，测试面板关闭了光标闪烁。当前只支持可唯一匹配的 X11 真彩色单窗口，要求 X 边框宽度为零，最大 1600×1200。界面按约 120 ms 一轮轮询。当前操作限于受支持控件的文本替换和调用，不支持任意坐标操作、视频编码或完整桌面接管。

## 实测

同机双 Xvfb，620×440 GTK 随机票号面板。BW 模型通过 SSH 调用。三轮都拒绝了接管前的推理结果，模型在重新获权后改正了人工输入的 123，点击 Verify，面板与独立回执均确认成功。

| 轮次 | 观察次数 | 全量 PNG 模拟字节 | 静止去重模拟字节 | 差分实测响应字节 |
|---|---:|---:|---:|---:|
| 1 | 46 | 810636 | 83307 | 33010 |
| 2 | 44 | 778446 | 83129 | 32624 |
| 3 | 46 | 797408 | 82107 | 32674 |
| 总计 | 136 | 2386490 | 248543 | 98308 |

基线用同一批解码图像替换 JSON 响应中的视频字段，其他元数据保持一致。统计成功观察的应用层响应，排除请求、动作、模型调用、SSH 开销及重试。三轮共 3 次全帧、9 次局部更新、124 次无像素更新。观察往返中位数 19.4 ms。测试画面静止比例高，不能代表动态视频或公网。未与 RustDesk 同场对测。
