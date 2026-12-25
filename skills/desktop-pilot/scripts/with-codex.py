#!/usr/bin/env python3
"""Start a user-selected Codex client with a task-scoped DesktopPilot MCP."""
import json
import os
from pathlib import Path
import sys
import subprocess
import tempfile


GUIDE = """已连接 desktop_pilot，当前会话只处理一个已授权的表单任务。
仅当用户明确要求填表并提交、信息齐全且匹配工具授权时，第一步直接调用 mcp__desktop_pilot__desktop_run_task 一次。
goal 逐字复制用户原文，保留原语言和标点。工具只有 goal 时仅传 goal。工具要求 values 时必须提供列出的全部手填字段，键用原字段名，值取自用户。自动读取的字段不传。不要猜值。
只询问、要求预览、缺值或未授权提交时不要调用，直接回答或说明缺什么。
不要找资源、读文件、运行命令或委派。调用后立即用一句话报告 verified 或错误，不要重试。"""


def main():
    if len(sys.argv) < 5 or '--' not in sys.argv[1:]:
        sys.exit('Usage: with-codex.py --login-file PATH [--desktop [--write]] | --invite-file PATH, optional --planner PROFILE --write [--guided | --inherit-home | --goal TEXT], then -- codex-390 [args...]')
    split = sys.argv.index('--')
    args, client = sys.argv[1:split], sys.argv[split+1:]
    if not client or not args or args[0] not in ('--login-file', '--invite-file'):
        sys.exit('Expected a private login or invitation file and a Codex command')
    sys.dont_write_bytecode = True
    from mcp_stdio import planner
    is_390 = Path(client[0]).name == 'codex-390'
    dedicated = is_390 and client[1:2] == ['exec'] and '--ephemeral' in client[2:]
    session = None
    if len(args) == 6 and planner(args[2:5]) and args[5] in ('--guided', '--inherit-home'):
        session = args[5]
        if not is_390:
            sys.exit(f'{session} is for a dedicated codex-390 session')
        args = args[:5]
    if len(args) == 7 and planner(args[2:5]) and args[5] == '--goal':
        if client[1:2] != ['exec'] or not args[6].strip():
            sys.exit('--goal requires nonempty text and a Codex exec command')
        # Preserve the original task verbatim when the guide is separate.
        client.append(args[6] if dedicated else GUIDE + '\n以下是用户原文\n' + args[6])
        args = args[:5]
    tail = args[2:]
    direct = not tail or (args[0] == '--login-file' and tail in
                          (['--desktop'], ['--desktop', '--write']))
    if len(args) < 2 or not os.path.isabs(args[1]) or not (direct or planner(tail)):
        sys.exit('Use absolute paths and --planner PROFILE --write or a direct mode.')
    if os.name != 'posix':
        sys.exit('Requires Linux or macOS')
    dp = Path(__file__).resolve().with_name('dp.py')
    # Paths only. MCP checks file ownership and permissions at startup.
    config = 'mcp_servers.desktop_pilot={command=' + json.dumps(sys.executable, ensure_ascii=False)
    config += ',args=' + json.dumps([str(dp), 'mcp', *args], ensure_ascii=False)
    # Codex filters inherited environment variables for MCP children. Preserve
    # the selected bundle without exporting other launcher environment data.
    bundle = os.environ.get('DESKTOP_PILOT_BIN')
    if bundle:
        if not os.path.isabs(bundle):
            sys.exit('DESKTOP_PILOT_BIN must be an absolute directory')
        config += ',env={DESKTOP_PILOT_BIN=' + json.dumps(bundle, ensure_ascii=False) + '}'
    config += ',required=true,startup_timeout_sec=20}'
    # Dedicated desktop sessions should not expose a local command runner.
    cmd = [client[0], '-c', config, '-c', 'features.shell_tool=false',
           '-c', 'features.unified_exec=false', *client[1:]]
    guided = session == '--guided' or (dedicated and planner(tail) and session is None)
    if not guided:
        os.execvp(client[0], cmd)

    # Isolate the dedicated agent from unrelated user MCP registrations.
    # Keep the real workspace and its project instructions unchanged.
    base = Path.home() / '.cache' / 'desktop-pilot'
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base, prefix='guided-') as home:
        (Path(home) / 'AGENTS.md').write_text(GUIDE, encoding='utf-8')
        return subprocess.call(cmd, env=dict(os.environ, CODEX_HOME=home))


if __name__ == '__main__':
    sys.exit(main())
