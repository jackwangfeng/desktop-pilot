# DesktopPilot Skill 安装指南

官网 Skill 0.20.2 配套已发布的 DesktopPilot 0.20.0。仓库版包含开发中的会话命令，使用时请从同一提交构建桌面工具并安装对应 Skill。Python 启动器要求 Python 3.9+，Windows 的基础自检和原生工具也可用 PowerShell。根据客户端选择以下一种方式，避免重复加载。安装前先备份同名旧目录。

## 国内桌面助手

- [腾讯 WorkBuddy](https://wb.tencentbuddy.com/docs/workbuddy/From-Beginner-to-Expert-Guide/Function-Description/Skills-Market) 在「专家·技能·连接器」中打开「技能」，选择「添加技能 → 上传技能」，选择官网提供的上传版 ZIP。
- [豆包工作](https://open.doubao.com/document/doubao-developer-guide/skill-development-specification) 有自定义技能上传入口的版本可选择上传版 ZIP。SKILL.md 直接位于压缩包根目录。若要求选择目录，解压文件夹版，选择包含 SKILL.md 的 desktop-pilot 文件夹。
- [千问办公 QwenWork](https://docs.qwenwork.cn/features/skills) 选择「扩展 → 技能 → 安装技能」，导入 SKILL.md 和全部配套文件。也可以将文件夹版解压到 `~/.qwenworkcn/skills/`。企业托管智能体需要另外配置工具和运行环境。
- 第一次对话建议使用「请用 DesktopPilot 只做本机 doctor 自检，报告平台、程序位置和可用能力。不要连接、截图或操作桌面。」若工作区是云端沙箱，须先由管理员配好能访问目标环境的工具。不要将登录文件上传到技能库。

## 文件夹安装

把文件夹版 ZIP 中整个 `desktop-pilot` 目录放入对应路径，保留 scripts 和 references，重新加载技能或重开会话。

| 宿主 | 用户技能目录 |
| --- | --- |
| Codex | `~/.agents/skills/` |
| Claude Code | `~/.claude/skills/` |
| [Cursor](https://cursor.com/docs/context/skills) | `~/.cursor/skills/` |
| [Gemini CLI](https://geminicli.com/docs/cli/using-agent-skills/) | `~/.gemini/skills/` |
| [OpenCode](https://opencode.ai/docs/skills/) | `~/.config/opencode/skills/` |
| [OpenClaw](https://docs.openclaw.ai/concepts/agent) | `~/.openclaw/skills/` |

其他支持 Agent Skills 的宿主，按其手册添加含 SKILL.md 的目录。运行工具的环境必须能访问脚本和桌面客户端。沙箱或纯聊天客户端可能没有这一权限。安装 Skill 不会授予远程访问权，也不包含模型和凭据。

## CLI

在技能目录运行 `python3 scripts/dp.py doctor`。Windows 可运行 `powershell -File scripts/dp.ps1 doctor`。自检不会连接远程电脑。若找不到工具，将 DESKTOP_PILOT_BIN 设为四个 pilot 程序所在的绝对目录。Windows 选择 ZIP 解压后的 DesktopPilot 目录，Mac 通常自动识别 /Applications/DesktopPilot.app/Contents/MacOS，Linux 使用解压后的 DesktopPilot/target/release。

没有技能系统时，宿主可直接用工具进程调用 dp.py。文档中的 desktop-pilot 对应 python3 和 scripts/dp.py 的绝对路径，desktop-pilot-task 对应 python3 和 scripts/desktop_task.py 的绝对路径。无需额外安装命令别名。模型需按具体任务配置。不要把密码放进参数、提示词或日志。

## MCP

支持 stdio 的宿主可直接启动以下进程。此示例用于 Linux 或 macOS 上的单窗口登录，先按 [连接指南](references/connect.md) 核对设备指纹及授权范围。将路径替换为实际绝对路径，登录文件仅本人可读写（0600），每个服务器配置对应一个明确授权的目标。客户端配置外层结构以宿主为准。

```json
{
  "command": "python3",
  "args": ["/path/to/desktop-pilot/scripts/dp.py", "mcp", "--login-file", "/private/path/login.json"],
  "env": {"DESKTOP_PILOT_BIN": "/path/to/bin"}
}
```

先调用 remote_observe 查看。操作权限以共享端实际授权为准。仅需查看时请使用只读共享。单次任务委派另见 [任务配置](references/planner.md)。

## 可选的会话复用

Linux 或 macOS 上，宿主可以给同一对话的所有工具进程注入相同的 DESKTOP_PILOT_SESSION_ID。每个对话使用独立随机 UUID，由可信宿主生成和管理。不要写入全局环境、共享配置或使用来自远端页面的值。只接受 16 至 128 个英文数字、字母、点、下划线、冒号或短横线。已有 CODEX_THREAD_ID 时优先使用原线程标识。

doctor 返回 guide_sessions=true 后，使用 session list 检查当前对话仍在运行的 --guide 连接。结束时使用 session quit。没有会话标识时继续使用原进程标准输入、MCP 或一次性任务。不要让不同对话共用标识。
