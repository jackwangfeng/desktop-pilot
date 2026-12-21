# 单窗口 AI 客户端

在仓库根目录运行 `cargo build --locked --release -p pilot-web --bins`，得到原生的 `pilot-cli` 和 `pilot-mcp`。Windows、macOS 和 Linux 可以用局域网邀请。Unix 系统也可继续用本地套接字，例如 `target/release/pilot-cli /path/to/controls.sock session`。

## 从标准输入连接

共享者单独授权一个窗口，并选择只读或允许控件操作。启动器把完整的 `pilot+ai://IPv4:端口#证书指纹.访问令牌` 加换行写入子进程标准输入第一行。指纹和令牌各占 64 个小写十六进制字符。只接受私有或回环 IPv4，拒绝普通查看邀请。客户端先核对 TLS 证书 SHA-256 指纹及 `pilot-ai1` 协议，随后才发送令牌。

请通过可信渠道传递邀请。勿把邀请放入命令参数、模型上下文、日志或版本库。下例假定已经有仅当前用户可读的临时邀请文件，文件末尾带换行。截图和控件内容也可能包含敏感信息，按不可信数据处理。

在 Linux 或 macOS 上保存一次截图并打印控件。输出文件必须尚不存在。

```sh
target/release/pilot-cli --invite-stdin observe window.png < "$HOME/.pilot-ai-invite"
```

在 Windows PowerShell 下可使用相同的调用方式。

```powershell
Get-Content -LiteralPath "$HOME\.pilot-ai-invite" -TotalCount 1 |
  .\target\release\pilot-cli.exe --invite-stdin observe window.png
```

## 连续操作

`session` 在邀请之后逐行读取 JSON，每次返回一行 JSON。可在管道中先送邀请，再送命令。下面只做观察和等待。

```sh
{
  cat "$HOME/.pilot-ai-invite"
  printf '%s\n' '{"op":"observe"}' '{"op":"wait_for","name":"保存","region":"right"}' quit
} | target/release/pilot-cli --invite-stdin session
```

- `{"op":"observe","image":true}` 返回控件、窗口、当前 `frame`、统计和 `png_base64`。省略 `image` 可跳过 PNG 输出。局域网的 `xid` 固定为 1，控件 ID 仅对当前观察有效。只读时 `actions` 为空。
- `{"op":"wait_for","name":"保存","role":"button","region":[300,0,300,400],"timeout_ms":1500}` 等待唯一启用的同名控件。角色和区域可省略。按控件中心点筛选，匹配多个返回 `ambiguous_control`。检查返回的 `control.actions` 后才可考虑操作。
- 可选 `stable_ms` 要求连续采样得到相同画面、窗口及控件信息，默认 0，最大 1000，必须小于等待预算。适用于弹窗或表单刚出现的场景，如 `{"op":"wait_for","name":"保存","stable_ms":120,"timeout_ms":5000}`。动画、闪烁光标和低帧率都可能导致超时。稳定等待不保证未来画面不变，动作仍由共享端重新校验。
- `{"op":"invoke","frame":"本次返回的 frame","id":"本次返回的控件 ID"}` 调用控件。`set_text` 另需 `value` 字符串，长度 1 至 256 个字符且不含控制字符。操作只使用同一进程中最近一次成功观察或查找返回的凭据，一次尝试即消耗。单次命令会退出，不能跨进程复用凭据。
- 操作后用 `wait_for` 检查预期结果。无控件画布可用 `{"op":"wait_change","region":"bottom","min_pixels":50}` 与上一次已解码画面比较。若中间没有再次读取画面，基线就是操作前的画面。返回变化像素数和包围框 `changed_rect`，不会获得操作权限。闪烁或动画也能触发变化，须重新观察图像以判断结果。无法定位目标时交给人工处理。
- 两种等待均支持 `left`、`right`、`top`、`bottom` 半幅区域，或相对图像左上角的 `[x,y,宽,高]` 像素矩形，默认全图。轮询预算 `timeout_ms` 为 1 至 5000 毫秒，默认 2000，正在进行的网络读取可能更久。

遇到超时、断线、过期帧或不确定的回执，先检查实际结果，尤其避免重复提交。人工接管时停止下发动作并发送 `{"op":"release"}`，清空客户端的帧和像素基线。恢复前重新观察。该命令无法撤回已派发的操作，也不会撤销邀请。用单行 `quit` 或关闭标准输入断开客户端。共享者可在共享端停止授权。

## 执行一次并核对回执

在同一个会话内先用 `observe` 或 `wait_for` 取得当前帧和允许操作的控件。CLI 的单行请求可以把动作与预期结果一起发送。

```json
{"op":"act_and_wait","frame":"当前帧","id":"当前控件","action":"invoke","expect":{"name":"Stored 482671","role":"label","stable_ms":100,"timeout_ms":2000}}
```

调用 MCP 的 `remote_act_and_wait` 时使用以下参数。

```json
{"frame":"当前帧","control_id":"当前控件","op":"invoke","expect":{"name":"Stored 482671","role":"label","stable_ms":100,"timeout_ms":2000}}
```

`expect.name` 是预期出现的完整无障碍名称，建议包含本次任务的单号。可省略角色，等待参数同 `wait_for`，组合操作暂不支持区域。也可用 `set_text` 并提供 `value`。多目标 CLI 还需要顶层 `target`。

| 结果 | 含义与处理 |
|---|---|
| `already_present` 或等待条件不合法 | 在派发前拒绝。核对之前的回执或更正条件。 |
| `acknowledged=true, verified=true` | 共享端确认动作，观察到唯一符合条件的新启用控件。可用返回的新帧继续。 |
| `acknowledged=true, verified=false` | 共享端确认动作，但等待超时、出现多个匹配或无法继续观察。仅查询应用记录，不自动重发。 |
| `acknowledged=null, outcome_unknown=true` | 发出动作后未收到有效响应。重新连接并核对记录，避免二次提交。 |

该操作最多发送一次写请求，之后只轮询画面和控件。程序可判断 UI 上是否出现指定回执，业务是否持久化仍由应用记录确认。多次独立调用之间没有全局去重。

## MCP 接入

运行 `target/release/pilot-mcp --invite-stdin`。启动器需在 MCP 的首个 `initialize` 消息之前注入邀请行，此后透明转发逐行 JSON-RPC。Linux 和 macOS 上，启动器可执行以下脚本。

```sh
#!/bin/sh
set -eu
{ cat "$HOME/.pilot-ai-invite" && cat; } | /absolute/path/to/pilot-mcp --invite-stdin
```

工具为 `remote_observe`、`remote_wait_for`、`remote_wait_change`、`remote_locate`、`remote_act`、`remote_act_and_wait` 和 `remote_release`。观察工具直接返回 PNG。动作参数使用 `control_id` 代替 CLI 的 `id`。局域网邀请不提供枚举、切换、置前窗口和坐标输入。

## 在画布上找回移动的图案

通过 `{"op":"observe","image":true}` 查看原图，记录 `stats.seq`。例如刚才的序号为 42，图案在左上角附近，预计下一帧会出现在右半边。在同一会话发送以下命令。

```json
{"op":"locate","base":42,"template":[12,20,32,32],"region":"right"}
```

`locate` 或 MCP 的 `remote_locate` 从最近的已验证图像裁出模板，读取一张新图再搜索。模板宽高各 8 至 128 像素，坐标和可选搜索区域相对于图像左上角。成功只返回新位置 `rect`、序号和最大通道误差，不提供点击凭据。仅支持原尺寸平移，缩放、旋转或重新排版请重新观察。中途调用其他读取命令会改变基线。

对比度过低、图像尺寸变化、过期基线或比较超过 3200 万个像素时停止。每个像素的 RGB 各通道绝对差均须不超过 8，若另有一处各通道误差也都不超过 16，返回 `ambiguous_image`。找不到可信位置则返回 `low_confidence`。此时可以重新观察后缩小搜索区域或交给人工处理。图像相似度无法确认对象的业务含义。

## 多应用和异常恢复

`pilot-cli --invites-stdin session` 在标准输入第一行接收 JSON 数组，启动器应把示意字符串替换为各自独立的真实 AI 邀请。支持 2 至 8 个私网端点，每个别名由 1 至 32 个英文字母、数字、下划线或连字符组成。启动时检查别名和端点是否重复，首次观察或查找时按需连接。

```json
[{"target":"source","invite":"源窗口的只读邀请"},{"target":"inbox","invite":"收件窗口的可写邀请"}]
```

之后每行必须包含明确的 `target`。下例从源窗口读取票号，在另一个窗口查找输入框。

```jsonl
{"target":"source","op":"observe"}
{"target":"inbox","op":"wait_for","name":"Incoming ticket"}
```

仅在业务已授权跨窗口传递该字段时，校验票号格式并使用收件窗口刚返回的控件 ID 和帧填入。再查找提交控件、调用一次，最后检查与票号对应的回执。切换窗口、请求失败或 `release` 会清空当前帧和模板基线，切回后必须重新观察。向指定目标发送 `disconnect` 可在本进程内永久关闭该连接。独立端点不会互相代发操作。

写入时失去回执会返回 `target_closed` 和 `outcome_unknown:true`，客户端不会重放。其他目标仍可使用。先人工核对应用回执，恢复时用有效邀请重新启动会话。此模式按顺序处理请求，无法撤销已经派发的操作。

### 复测

`cargo test --locked -p pilot-web` 包含模板移动、模糊或重复图案拒绝、预算耗尽、手动接管和双 TLS 端点测试。双端点测试运行真实 CLI 子进程，模拟服务收到写入后立即断开，检查客户端没有重复提交且另一端可继续工作。

Linux 安装好 Xvfb、D-Bus、xdotool、Python GTK 3 和 AT-SPI 等本地共享端依赖后，在仓库根目录执行以下命令。把 `PRIVATE_IP` 设为本机测试用的私有 IPv4 地址，测试期间会短暂监听两个端口。

```sh
cargo build --release --locked
timeout 25 xvfb-run -a -s '-screen 0 1440x900x24' dbus-run-session -- \
  python3 web-live/wasm/tests/ai_multi_gtk.py "$PRIVATE_IP"
```

这个用例使用同一台 Linux 主机上的两个独立 GTK 进程和真实 TLS 邀请。它从只读窗口取随机六位票号，检查切回收件窗口后旧帧失效，再重新查找输入框、填入并提交。提交后，客户端在没有子控件的栅格图中找回向右移动 320 像素的图案。测试同时核对界面提示和只有一条记录的文件回执，断开收件窗口后验证源窗口仍可观察。跨物理机器、焦点抢占和重复弹窗需另外验证。

在上述双窗口命令末尾加 `--missing-confirmation` 可复现提交已写入、等待的提示不存在的情况。测试确认超时后旧帧不能再次提交，再读取真实回执并核对文件只有一行。
