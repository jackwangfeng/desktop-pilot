# 从远端读取真实控件

运行 `scripts/workflow.sh controls` 复现。Linux X11 演示使用两个独立 Xvfb、TigerVNC、x11vnc、D-Bus、GTK 3、AT-SPI 2、xdotool 和 ffmpeg。启动器复用项目测试环境，需要 uv、Rust 和系统 Python 的 gi 绑定。此模式不连接 BW。VNC 用来观看，MCP 通过独立的 Unix 套接字读控件、执行动作。

## 两台机器如何连接

远端需要能访问目标桌面会话的 DISPLAY、XAUTHORITY 和 D-Bus。在该桌面的终端运行下列命令，选中授权窗口。远端只需 scripts/remote_controls.py、系统 Python、PyGObject、AT-SPI 2 与 xdotool。

```bash
dir=$(mktemp -d)
wid=$(xdotool selectwindow)
title=$(xdotool getwindowname "$wid")
printf '%s\n' "$wid" "$title" "$dir/controls.sock"
python3 scripts/remote_controls.py "$wid" "$title" --socket "$dir/controls.sock"
```

默认只读。若需操作，在启动远端进程时追加 `--allow-actions`。只对可信客户端和授权窗口启用。会话只接受一次连接，断线后需要重启。窗口必须能通过 PID、标题和矩形唯一匹配 AT-SPI 顶层对象。部分带装饰窗口或缩放设置会导致匹配失败。

本地通过已有的 SSH 别名建立 Unix 套接字转发，把下方远端路径和主机名换成实际值。两侧目录都应仅当前用户可访问。演示验证了本机套接字，尚未在两台主机上验证转发。

```bash
dir=$(mktemp -d)
echo "$dir/controls.sock"
ssh -NT -o ExitOnForwardFailure=yes -L "$dir/controls.sock:/tmp/REMOTE_DIR/controls.sock" HOST
```

把 `target/ff-env/bin/python scripts/control_client.py /tmp/LOCAL_DIR/controls.sock` 配为本地 stdio MCP 启动命令，使用绝对路径。本地 Python 需安装 mcp 包。也可用 `tests/office/match.sh --prepare` 准备项目环境。

## 操作约定

1. 调用 `remote_observe`，获得单次使用的 frame、window 和 controls。window 包含 XID、进程 ID、标题、屏幕编号、矩形及 AT-SPI 对象。矩形依次为远端屏幕 x、y、宽、高。控件 ID 为 D-Bus 总线名与对象路径，仅在本次会话内有效。
2. 从返回表中选取控件，向 `remote_act` 传入 frame、control_id、op。输入使用 set_text 和 value，按钮使用 invoke。只允许该控件 actions 列出的动作。远端重新读表，确认目标仍匹配才执行。每次尝试消耗一帧，15 秒过期。断线或超时后先核对结果，避免重复提交。
3. 重新观察并检查业务结果。动作返回成功只代表调用被接受。默认跳过密码角色，不传输入框当前值。可见标签、控件名称和标题仍可能包含敏感数据。快照校验不覆盖输入框内容变化，也不能保证检查和调用之间界面绝不变化。

控件表是过滤后的扁平列表，最多遍历 512 个节点。暂不支持 Windows UI Automation、Wayland 或纯画布内的自绘控件。演示按控件名选择目标，未测试任意任务规划。可用 `PYTHONPATH=scripts /usr/bin/python3 -m unittest discover -s tests/remote` 运行协议单测。
