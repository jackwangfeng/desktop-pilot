# 本机助手集成测试

在单独的交互式测试桌面运行，避免同时进行其他操作。两组测试均以应用回调验收，不向外部网站提交数据。

## macOS

在测试目录准备 `pilot-agent/target/release/`，放入同一构建的 pilot-agent、pilot-cli 和 libpilot_host.dylib。将本目录的 front.swift、page.html、mac.py 放在测试目录。在已授权辅助功能和录屏的 iTerm2 中执行以下命令。

```sh
swiftc front.swift -o front
open -na 'Google Chrome' --args --user-data-dir="$PWD/chrome-p1" \
  --force-renderer-accessibility=complete --no-first-run --no-default-browser-check \
  --window-size=980,720 "file://$PWD/page.html"
```

切回 iTerm2，保持页面打开且没有其他同名窗口。运行 `python3 mac.py`。必须看到 `verified Pilot Assistant Lab 深圳 com.googlecode.iterm2`。页面仅在表单提交事件中设置该标题。重新加载页面再复测。微信如已打开，仅统计控件，不触发微信动作。

单独检查普通 Chrome 时可显式设置 `ALLOW_INPUT_ONLY=1`。若不能点击，则另发仅填写的请求，以 input 事件更新的标题为准。此项不计为两步成功。

## Windows

将 Fixture.cs、windows.py、pilot-cli.exe 和 pilot-agent.exe 放到同一测试目录。使用安装了 .NET Framework 和 Python 3 的交互式 Windows 会话，在 cmd 中执行以下命令。

```bat
%WINDIR%\Microsoft.NET\Framework64\v4.0.30319\csc.exe /nologo /target:winexe Fixture.cs
python -X utf8 windows.py
```

创建两个 WinForms 进程，要求一个位于前台。检查预览内容被更改时拒绝、后台中文写入时表单未激活、按钮回调仅一次、重复填写被拒绝、用户正在操作的目标不能做后台写入。最后仅在测试窗仍在前台时模拟一个单位的鼠标移动，验证前台会话停止且后续请求仍被拒绝。结束时关闭测试程序。

## 计时

`preview_ms` 和 `write_ms` 使用测试机单调时钟，分别从启动 CLI 到进程返回，包含启动、观察和校验。Windows 正常写入取紧接成功回调记录之前的 write_ms，另有拒绝路径的计时。计时不包含 Flutter 倒计时、手工确认、另行等待回调的时间和 SSH 往返。样本只用于排查这两个固定流程，不代表通用应用的成功率。

## 2026-12-24 两步任务实测

两端分别在优化前后各跑三次。表中为每次独立启动命令的墙钟毫秒数，保留慢样本。Mac 使用完整辅助功能模式的 Chrome 和本地 HTML，Windows 使用两个 WinForms 进程。两台机器、两套应用，不能用于横向排名。

| 机器及版本 | 预览三次 | 正常执行三次 | 执行中位数 | 回调验证 |
| --- | --- | --- | --- | --- |
| 167 固定等待 | 355.1 / 390.7 / 367.2 | 442.6 / 469.9 / 452.9 | 452.9 | 3/3 |
| 167 自适应等待 | 614.3 / 185.5 / 173.5 | 249.2 / 231.4 / 262.1 | 249.2 | 3/3 |
| 117 带截图核对 | 955.0 / 873.9 / 980.2 | 1270.9 / 1118.9 / 1296.8 | 1270.9 | 3/3 |
| 117 后台原生控件 | 763.6 / 841.5 / 918.4 | 714.9 / 842.0 / 583.2 | 714.9 | 3/3 |

167 的预览仍有一次超过 600 毫秒。普通 Chrome 配置下只验证了填写，按钮未提供 AXPress。微信停在登录页，仅验证只读控件枚举。117 每轮同时验证了更改请求、重复填写、前台拒绝和中途接管。未测试第三方自绘控件。此表没有 Freefall 同任务对照数据。
