"""Bind an isolated viewer window to DesktopPilot's guarded X11 MCP backend."""

import argparse
import os
import subprocess
from pathlib import Path

from video_stream import private_display


def window_title(wid):
    private_display()
    if not str(wid).isdecimal() or int(wid) <= 0:
        raise ValueError("numeric window ID required")
    return subprocess.check_output(
        ["xdotool", "getwindowname", str(wid)], text=True, timeout=2
    ).rstrip("\n")


def bind(wid, expected):
    title = window_title(wid)
    if not expected or title != expected:
        raise ValueError("viewer changed")
    return ["--mcp-web", str(wid), "--site", title]


def viewer_args(socket):
    private_display()
    path = Path(socket).resolve(strict=True)
    if not path.is_socket():
        raise ValueError("expected a local VNC Unix socket")
    return [
        "vncviewer",
        "-SendClipboard=0",
        "-AcceptClipboard=0",
        "-ReconnectOnError=0",
        "-geometry",
        "1024x768+0+0",
        str(path),
    ]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("window_id", type=int)
    parser.add_argument("title", help="Exact viewer title")
    args = parser.parse_args()
    binary = os.environ.get(
        "PILOT",
        str(Path(__file__).resolve().parents[1] / "target/release/desktop-pilot"),
    )
    os.execv(binary, [binary, *bind(args.window_id, args.title)])
