"""Run inside the private macOS bench, one new FixtureApp per sample."""

import ctypes
import json
import os
import re
import signal
import subprocess as sp
import sys
import time
from pathlib import Path

GOALS = {
    "Triple": "type Rome into City Search and Hazel into Team Search and Pine into Item Search, then press Apply once",
    "Single": "enter the exact text Hazel in the search field, then press the Search button once",
    "Pair": "type Rome into City Search and Hazel into Team Search, then press Apply once",
    "Steps": "type Hazel into Search, press Search once, then press Details, then press Preview, then press Finish. Each press reveals the next button. Wait for it and continue until Finish is pressed",
    "Form": "type Rome into City and Hazel into Team, then press Apply once",
}


GOALS["Wizard"] = GOALS["Steps"]


def goal(kind):
    return "In FixtureApp only, " + GOALS[kind] + ". Stop when Completed is shown."


def now():
    lib = ctypes.CDLL(None)
    lib.mach_absolute_time.restype = ctypes.c_ulonglong
    d = (ctypes.c_uint * 2)()
    lib.mach_timebase_info(ctypes.byref(d))
    return lib.mach_absolute_time() * d[0] / d[1] / 1e9


def validate_positions(stamp, i):
    positions = json.loads(Path(str(stamp) + ".positions").read_text())
    shifted = i > 0 and i % 2 == 0
    if not positions or any(x != (215 if shifted else 155) for x, y in positions):
        raise ValueError("wrong x offset")
    if len(positions) > 1 and (positions[0][1] < positions[-1][1]) != shifted:
        raise ValueError("wrong field order")


def check_events(stamp, kind, start, expected_value=None):
    events = (
        [line.split(" ", 2) for line in stamp.read_text().splitlines()]
        if stamp.exists()
        else []
    )
    actions = {
        "Wizard": ["Search", "Details", "Preview", "Finish"],
        "Steps": ["Search", "Details", "Preview", "Finish"],
        "Triple": ["Apply"],
        "Pair": ["Apply"],
        "Form": ["Apply"],
    }.get(kind, ["Search"])
    value = "Rome|Hazel" if kind in ("Pair", "Form") else "Hazel"
    if kind == "Triple":
        value = "Rome|Hazel|Pine"
    if expected_value is not None:
        value = expected_value
    ok = [e[1] for e in events] == actions and all(e[2] == value for e in events)
    return ok, round((float(events[-1][0]) - start) * 1000, 1) if ok else None


def run(kind, port, out, i):
    fixture = Path("named/FixtureApp.app").resolve()
    log = out / str(i)
    stamp = out / f"{i}.events"
    if (
        sp.run(["pgrep", "-x", "FixtureApp"], stdout=sp.DEVNULL, check=False).returncode
        != 1
    ):
        raise RuntimeError("FixtureApp already active")
    sp.run(
        [
            "open",
            "-n",
            "--env",
            "FLOW_KIND=" + kind,
            "--env",
            "FLOW_LOG=" + str(stamp),
            "--env",
            "FLOW_SHIFT=" + str(int(i > 0 and i % 2 == 0)),
            str(fixture),
        ],
        check=True,
    )
    time.sleep(1)
    pid = int(sp.check_output(["pgrep", "-x", "FixtureApp"], text=True))

    def owns():
        return sp.check_output(
            ["ps", "-p", str(pid), "-o", "comm="], text=True
        ).startswith(str(fixture) + "/")

    if not owns():
        raise RuntimeError("wrong target")
    try:
        validate_positions(stamp, i)
        text = goal(kind) if not i else "run " + kind
        client = sp.Popen(
            [
                "open",
                "-W",
                "-n",
                "--stdout",
                str(log),
                "--stderr",
                str(log) + ".err",
                "/Applications/Freefall Drive Test.app",
                "--args",
                "connect",
                "--mode",
                "drive",
                "--drive-consent",
                "--brain",
                "ws://127.0.0.1:" + port,
                "--capture",
                "app",
                "--target-app",
                "FixtureApp",
                "--text",
                text,
                "--once",
                "12"
                if not i and kind in ("Steps", "Wizard")
                else ("7" if not i else "5"),
            ]
        )
        until = time.monotonic() + 12
        start = None
        while time.monotonic() < until and client.poll() is None:
            if log.exists() and "input.text.append" in log.read_text():
                start = now()
                break
            time.sleep(0.001)
        client.wait(timeout=20)
        trace = log.read_text()
        session = re.search(r"session.created (s_\w+)", trace)
        if not session or not start:
            raise RuntimeError(trace[-300:])
        ok, ms = check_events(stamp, kind, start)
        return {
            "kind": kind,
            "trial": i,
            "variant": "learn" if not i else ("layout" if i % 2 == 0 else "same"),
            "session": session[1],
            "verified": ok,
            "app_ms": ms,
        }
    finally:
        if owns():
            os.kill(pid, signal.SIGTERM)
        time.sleep(0.35)


if __name__ == "__main__":
    kind, port, folder = sys.argv[1:]
    out = Path(folder).resolve()
    out.mkdir()
    for i in range(5):
        r = run(kind, port, out, i)
        print(json.dumps(r), flush=True)
        if not r["verified"] and i == 0:
            break
        if i == 1 and not r["verified"] and kind == "Form":
            break
