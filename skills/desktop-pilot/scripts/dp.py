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
        print("dp.py doctor | {cli,agent,resident,mcp} [native arguments...]")
        return 0
    tool, *args = argv
    if tool not in (*TOOLS, "doctor") or (tool == "doctor" and args):
        raise ValueError("unknown command or unexpected doctor arguments")
    paths = locate()
    if tool == "doctor":
        output = subprocess.check_output(
            [paths["agent"], "--capabilities"], stdin=subprocess.DEVNULL, timeout=10
        )
        print(
            json.dumps(
                {
                    "platform": sys.platform,
                    "bin": str(paths["agent"].parent),
                    "tools": list(paths),
                    "capabilities": json.loads(output),
                },
                ensure_ascii=False,
            )
        )
        return 0
    if any("pilot+ai://" in arg.lower() for arg in args):
        raise ValueError("Supply AI invitations through --invite-stdin, never argv")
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
