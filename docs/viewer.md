# DesktopPilot 查看器

局域网查看优先使用 [0.9 直连邀请](direct.md)。浏览器直接打开共享端的 HTTPS 邀请即可查看，获授权后可启用键鼠控制。以下为 SSH 连接方式。

按 [Mac 共享端说明](mac-live.md)启动测试会话或手动选择窗口。SSH 转发单个 Unix 套接字，不需要公网中继。默认查找内置演示，外部窗口需先在 Mac 点开始共享，再用环境变量 PILOT_SOCKET 指定界面显示的远端路径。每次连接使用一个客户端，切换前先退出当前客户端。

## 从源码构建

在仓库根目录运行。安装 Rust 和 Flutter 桌面开发工具，按需选择构建目标。Linux 发布包已包含构建产物。

```sh
cargo build --release --locked -p pilot-web --bins
rustup target add wasm32-unknown-unknown
bash scripts/build-viewer.sh web
bash scripts/build-viewer.sh linux  # 在 Mac 上改用 macos
```

## 查看和操作

以下命令各自独立。把 user@host 换成 SSH 登录地址。

```sh
scripts/mac-live.sh user@host --web
scripts/mac-live.sh user@host --native
scripts/mac-live.sh user@host --cli observe ticket.png
scripts/mac-live.sh user@host --cli session
scripts/mac-live.sh user@host --mcp
```

浏览器打开终端打印的本机临时地址，请保密完整链接。网关只监听 127.0.0.1，校验令牌，仅转发 live 请求，去掉动作凭证和控件内容。Flutter Web 通过 Rust WASM 解码，原生 Flutter 通过 FFI 调用同一解码器。独立启动原生可执行文件时设置 PILOT_SOCKET 为本地已转发套接字，或设置 PILOT_URL 为本机网关完整链接。macOS 可执行文件位于 DesktopPilot.app/Contents/MacOS/DesktopPilot。

上述本机网关仅支持只读。两种 Flutter 查看器均使用无损 PNG 整帧和差分。F1 适应窗口，F2 一个源像素对应一个显示像素，F3 整数放大两倍。超出视口时可拖动。Mac 当前按窗口逻辑点采集，Retina 的物理像素可能更多。视频预览自动切换与人工接管仍由原有 Live 客户端提供。

Rust 应用可直接使用 pilot_web::agent::Agent。CLI 和 stdio MCP 共用该实现。单次 observe 只写新文件，后续动作需要在同一个 session 内完成。逐行输入 JSON，从最近一次观察复制 frame 和控件 id。每次动作后重新观察，凭证 15 秒失效，画面或控件变化时会拒绝执行。

```jsonl
{"op":"observe"}
{"op":"set_text","id":"field","frame":"替换为刚收到的凭证","value":"123456"}
{"op":"observe"}
{"op":"invoke","id":"verify","frame":"替换为新凭证"}
```

输入 quit 结束会话。MCP 工具名为 remote_observe 和 remote_act，后者使用 control_id。默认不调用外部模型。

## 静态清晰度验证

在同一静止的内置测试窗口先保存 CLI PNG，再打开 Web 页面。Chrome 视口 1240×810，设备像素比 1，按 F2 后截取页面为 web.png。对于 620×360 的演示窗口可用 ImageMagick 复核差异像素数。

```sh
convert web.png -crop 620x360+310+241 +repage crop.png
compare -metric AE ticket.png crop.png null:
```

本次结果为 0。该测试用同一套解码器的两条显示路径交叉验证。另用 [Mac 合成滚动测试](hybrid.md)独立比较解码后 RGB 与编码前摘要，16 个无损帧全部相同，20 个视频预览帧有差异。两项测试均未与其他产品同机对照。

## AI 等待目标控件

在现有 Unix 套接字 CLI 会话中发送以下请求，或在 MCP 调用 `remote_wait_for` 并省略 `op` 字段。

```json
{"op":"wait_for","name":"Verified","role":"label","timeout_ms":2000}
```

执行器约每 80 毫秒重新观察一次，精确匹配已启用控件的名称和可选角色。成功返回唯一控件、窗口编号、一次性 frame、观察次数、响应字节数与耗时。多项匹配返回 `ambiguous_control`，超时返回 `wait_timeout`。等待预算为 1 至 5000 毫秒，默认 2000，已发出的观察仍受连接本身的超时限制。等待过程不点击、不重放上次操作，失败后需重新观察。

等待只验证当前状态。重要提交应另外核对具体票号或回执，避免把上一次的成功提示当作本次结果。使用 `tests/remote/live_mcp.py` 验证 GTK 窗口的随机票号、超时、动作凭证与应用回执。此接口需要授权的本机或 SSH 控件通道，普通 LAN 查看链接仍隐藏控件内容。
