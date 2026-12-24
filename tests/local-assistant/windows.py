"""Run in an interactive test user's desktop. Only touches our two WinForms windows."""

import ctypes
import json
import os
import subprocess as sp
import time
from pathlib import Path

root = Path(__file__).resolve().parent
os.chdir(root)
apps = []


def call(tool, args, request=None):
    start = time.perf_counter()
    p = sp.run(
        [root / (tool + ".exe"), *args],
        input=None if request is None else json.dumps(request).encode() + b"\n",
        check=False,
        capture_output=True,
        timeout=10,
        creationflags=sp.CREATE_NO_WINDOW,
    )
    if tool == "pilot-agent":
        print(
            "write_ms" if "--write" in args else "preview_ms",
            round((time.perf_counter() - start) * 1000, 1),
        )
    if not p.stdout:
        raise RuntimeError(p.stderr[:180])
    return json.loads(p.stdout)


def launch(which):
    title = f"PilotAssist-{which}-{os.getpid()}"
    p = sp.Popen([root / "Fixture.exe", title], creationflags=sp.CREATE_NO_WINDOW)
    apps.append(p)
    for _ in range(30):
        time.sleep(0.25)
        for w in call("pilot-cli", ["--local", "list_windows"])["windows"]:
            if w["pid"] == p.pid and w["title"] == title:
                return w
    raise RuntimeError("test window not ready")


def test():
    target = launch("target")
    other = launch("other")
    time.sleep(0.5)

    def front():
        return ctypes.windll.user32.GetForegroundWindow() & 0xFFFFFFFF

    if front() == target["xid"]:
        target, other = other, target
    if front() != other["xid"]:
        ctypes.windll.user32.SetForegroundWindow(other["xid"])
        time.sleep(0.35)
    print("front", front(), target["xid"], other["xid"])
    initial = front()
    for w in [target, other] if initial == other["xid"] else [target]:
        req = {"window": w["xid"], "text": "把City填成深圳，然后点击Preview"}
        preview = call("pilot-agent", ["--assist"], req)
        print("preview", preview.get("ok"), preview.get("error"))
        if not preview.get("preview"):
            raise RuntimeError(preview)
        req["preview"] = preview["preview"]
        if w == target:
            changed = call(
                "pilot-agent",
                ["--assist", "--write"],
                dict(req, text=req["text"].replace("深圳", "广州")),
            )
            assert changed.get("error") == "preview_changed"
            print("stale preview rejected")
            assert not (root / (w["title"] + ".typing")).exists()
        report = call("pilot-agent", ["--assist", "--write"], req)
        time.sleep(0.2)
        log = root / (w["title"] + ".events")
        print(
            "action",
            report,
            front() == other["xid"],
            log.read_text(encoding="utf-8") if log.exists() else "-",
        )
        assert front() == initial
        if w == target:
            assert report["ok"] and log.read_text(encoding="utf-8") == "深圳|"
            assert log.with_suffix(".typing").read_text() == "background"
            print("checking repeat")
            retry = call("pilot-agent", ["--assist", "--write"], req)
            assert retry["ok"] is False and log.read_text(encoding="utf-8") == "深圳|"
            assert log.with_suffix(".typing").read_text() == "background"

        else:
            assert report.get("error") == "user_takeover" and not log.exists()
    assert initial == other["xid"]
    with sp.Popen(
        [root / "pilot-cli.exe", "--local", str(initial), "--write", "session"],
        env=dict(os.environ, PILOT_UIA_MODE="foreground"),
        stdin=sp.PIPE,
        stdout=sp.PIPE,
        creationflags=sp.CREATE_NO_WINDOW,
    ) as session:

        def observe():
            session.stdin.write(b'{"op":"observe","controls_only":true}\n')
            session.stdin.flush()
            return json.loads(session.stdout.readline())

        assert observe()["ok"]
        assert front() == initial
        ctypes.windll.user32.mouse_event(1, 1, 0, 0, 0)
        time.sleep(0.15)
        first = observe()
        second = observe()
        print("input takeover", first.get("error"), second.get("error"))
        assert (
            first.get("error") == "user_takeover" and second.get("error") == "stopped"
        )
    print("PASS")


try:
    test()
finally:
    for app in apps:
        app.terminate()
