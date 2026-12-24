"""Track bound windows; never type based on ID or geometry alone."""

import json
import os
import subprocess
import time
from pathlib import Path

from layout import layout, rooms

host = os.environ.get("DP_CHAT_HOST", "")


def remote(cmd):
    if not host:
        raise ValueError("missing DP_CHAT_HOST")
    return subprocess.check_output(
        [
            "ssh",
            "-n",
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=4",
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPersist=120",
            "-o",
            "ControlPath=" + str(Path.cwd() / "ssh-mac"),
            host,
            "cd ~/.local/lib/dp-chat && " + cmd,
        ],
        timeout=6,
    )


def bind(data):
    windows = {}
    for w in data["windows"]:
        for key, (pid, ident, width, height, _) in rooms.items():
            if [w[k] for k in ("pid", "id", "width", "height")] == [
                pid,
                ident,
                width,
                height,
            ]:
                windows[key] = w
    return windows


def snapshot():
    raw = remote(
        "touch lease && date +%s && (cat signals.json 2>/dev/null || echo '{}')"
    )
    now, blob = raw.split(b"\n", 1)
    data = json.loads(blob)
    if (
        data.get("state") != "running"
        or not data.get("hostPID")
        or abs(int(now) - data.get("at", 0)) > 2
    ):
        return {}, False, {}
    return bind(data), data["foreground"], data["counts"]


def bring(m, group, frame, w=None):
    if w is None:
        wins, fg, _ = snapshot()
        if not fg:
            raise ValueError("paused")
        w = wins.get(group)
    if not w or not w["tab"] or not m.controllable or frame.size != (1920, 1080):
        raise ValueError("paused")
    x, y = w["x"], w["y"]
    if x < 0 or y < 0 or x + w["width"] > 1920 or y + w["height"] > 1080:
        raise ValueError("paused")
    if not w["clear"]:
        if Path("STOP").exists():
            raise ValueError("paused")
        m.read(
            [{"kind": "click", "x": x + 90, "y": y + 17, "count": 1, "button": "left"}]
        )
        # The main app publishes asynchronously, so the first sample may
        # still show the previous z-order. Never click a second time.
        for _ in range(10):
            time.sleep(0.12)
            wins, fg, _ = snapshot()
            top = wins.get(group)
            if not fg or not top or (top["x"], top["y"]) != (x, y):
                raise ValueError("paused")
            if top["clear"]:
                break
        else:
            raise ValueError("paused")
        frame = m.read()
    return frame, layout(group, w)


class Scheduler:
    def __init__(self):
        self.seen = {}
        self.due = {}
        self.dirty = set()

    def choose(self, wins, signals, now):
        waiting = []
        for g, w in wins.items():
            count = signals.get(str(w["id"]))
            if g in self.dirty or not w["tab"]:
                continue
            deadline = self.due.get(g, 0)
            changed = count != self.seen.get(g)
            if changed or now >= deadline:
                waiting.append((not changed, deadline, g))
        return min(waiting)[2] if waiting else None

    def observed(self, g, w, signals, now, dirty):
        count = signals.get(str(w["id"]))
        self.seen[g] = count
        self.due[g] = now + (60 if count is not None else 4)
        if dirty:
            self.dirty.add(g)
        else:
            self.dirty.discard(g)
