#!/usr/bin/env python3
"""Locate one complete DesktopPilot toolset and preserve the native stdio protocol."""

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

TOOLS = ("cli", "agent", "resident", "mcp")


def candidates():
    configured = os.environ.get("DESKTOP_PILOT_BIN")
    if configured:
        root = Path(configured).expanduser()
        if not root.is_absolute():
            raise ValueError("DESKTOP_PILOT_BIN must be an absolute directory")
        yield root
        return
    if sys.platform == "darwin":
        for prefix in (Path("/Applications"), Path.home() / "Applications"):
            yield prefix / "DesktopPilot.app/Contents/MacOS"
    elif os.name == "nt":
        for key in ("LOCALAPPDATA", "ProgramFiles"):
            if os.environ.get(key):
                yield Path(os.environ[key]) / "DesktopPilot"
    else:
        yield Path.home() / ".local/share/desktop-pilot/current/target/release"
    repo = Path(__file__).resolve().parent.parent.parent.parent
    if (repo / "pilot-agent/Cargo.toml").is_file():
        yield repo / "target/release"
    if binary := shutil.which("pilot-agent"):
        path = Path(binary)
        if path.is_absolute() and path.parent.resolve() != Path.cwd().resolve():
            yield path.resolve().parent


def locate():
    ext = ".exe" if os.name == "nt" else ""
    for root in candidates():
        paths = {t: root / ("pilot-" + t + ext) for t in TOOLS}
        if all(p.is_file() and os.access(p, os.X_OK) for p in paths.values()):
            return paths
    raise ValueError(
        "Install the full DesktopPilot bundle or set DESKTOP_PILOT_BIN to its trusted binary directory"
    )


def main(argv):
    if not argv or argv[0] in ("-h", "--help"):
        print("dp.py doctor | desktop ADDRESS --guide --pin HEX [--via ALIAS] [--write] | {cli,agent,resident,mcp} [native arguments...]")
        if os.name == "posix":
            print("Background: session start --login-file FILE [--via ALIAS] [--write] | session list | session flow < PLAN.json | session goal < GOAL_FILE | session look | session page | session find LABEL | session fill LABEL < VALUE_FILE | session send | session type VIEW | session type_and_enter VIEW | session paste VIEW | session quit")
            print("Multi-step desktop goals: desktop-pilot-task --auto --help")
            print("Standard MCP: mcp --login-file PATH [--desktop [--write]] | mcp --invite-file PATH")
            print("Form: do (--login-file PATH | --invite-file PATH) --planner PROFILE --write 'GOAL' (or - for stdin)")
            print("One task: task (--login-file PATH | --invite-file PATH) --planner PROFILE --write < task.json")
            print("Planner MCP: mcp (--login-file PATH | --invite-file PATH) --planner PROFILE --write")
        return 0
    tool, *args = argv
    if tool == "session":
        sys.dont_write_bytecode = True
        from guide_session import manage
        return manage(args)
    if tool not in (*TOOLS, "doctor", "desktop", "task", "do") or (tool == "doctor" and args):
        raise ValueError("unknown command or unexpected doctor arguments")
    paths = locate()
    if tool == "desktop":
        sys.dont_write_bytecode = True
        from desktop_session import session
        return session(paths["cli"], args)
    if tool == "doctor":
        sys.dont_write_bytecode = True
        from guide_session import session_scope
        help_text = subprocess.check_output(
            [paths["cli"], "--help"], stdin=subprocess.DEVNULL, timeout=10
        )
        password = all(flag in help_text for flag in (b"--password-stdin", b"--fingerprint"))
        guide = b"Desktop guide:" in help_text
        mode = " --guide" if guide else ""
        next_step = "Follow next." if guide else "Use JSON actions with frame."
        output = subprocess.check_output(
            [paths["agent"], "--capabilities"], stdin=subprocess.DEVNULL, timeout=10
        )
        print(
            json.dumps(
                {
                    "platform": sys.platform,
                    "desktop_flow": b"flow with view" in help_text,
                    "desktop_run_goal": b"--desktop-goal" in help_text,
                    "mcp_private_file": os.name == "posix",
                    "bin": str(paths["agent"].parent),
                    "resolved_bin": str(paths["cli"].resolve().parent),
                    "cli_password_login": password,
                    "cli_remote_desktop": b"--password-stdin --desktop" in help_text,
                    "cli_desktop_keepalive": b"Desktop keepalive:" in help_text,
                    "cli_ssh_jump": os.name == "posix" and b"--via SSH_ALIAS" in help_text and bool(shutil.which("ssh")),
                    "desktop_guide": guide,
                    "guide_sessions": guide and os.name == "posix" and bool(session_scope()),
                    "desktop_task_hint": ("Plan from session look. Use desktop_flow or pipe a JSON plan to desktop-pilot session flow for visible controls." if b"flow with view" in help_text else "Use desktop-pilot-task --auto with an explicit scope and receipt."),
                    "cli_app_actions": b"open_app, focus_window, wait_window" in help_text,
                    "desktop_runtime": b"Desktop runtime:" in help_text,
                    "desktop_streams": b"Desktop streams:" in help_text,
                    "desktop_controls": b"mode=controls" in help_text,
                    "desktop_guard": "target-v1" if b"Desktop guide: target-v1" in help_text else None,
                    "desktop_hint": f"dp.py desktop ADDRESS{mode} --pin VERIFIED_HEX [--via ALIAS] [--write]. Supply only the password on stdin line 1. {next_step} Keep this session open." if b"--password-stdin --desktop" in help_text else None,
                    "login_hint": (
                        "Verify --fingerprint. For full desktop follow desktop_hint. Window mode uses cli --password-stdin session."
                        if password
                        else "Upgrade the local CLI to 0.18.5+ for password login. Do not use a password as an invitation."
                    ),
                    "tools": list(paths),
                    "capabilities": json.loads(output),
                },
                ensure_ascii=False,
            )
        )
        return 0
    if any("pilot+ai://" in arg.lower() for arg in args):
        raise ValueError("Supply AI invitations through --invite-stdin, never argv")
    if tool in ("task","do"):
        sys.dont_write_bytecode = True
        from mcp_stdio import run_task
        return run_task(paths["agent"], args, goal_only=tool == "do")
    if tool == "mcp" and args[:1] in (["--login-file"], ["--invite-file"]):
        sys.dont_write_bytecode = True
        from mcp_stdio import start
        return start(paths["mcp"], args, paths["agent"])
    command = [str(paths[tool]), *args]
    if os.name == "nt":
        return subprocess.call(command)
    os.execv(command[0], command)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        print(f"DesktopPilot: {exc}", file=sys.stderr)
        sys.exit(2)
