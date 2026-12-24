"""Paired executor-only comparison on a private interactive Mac desktop."""

import json
import os
import select
import subprocess as sp
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

from mac_routines import now
from mac_skills import BIN, FIELDS, run


def receive(child):
    if not select.select([child.stdout], [], [], 5)[0]:
        child.kill()
        raise TimeoutError("executor timed out")
    line = child.stdout.readline()
    if not line:
        raise RuntimeError(f"executor exited {child.wait()}")
    return line.strip()


def send(child, wire):
    child.stdin.write(wire + "\n")
    child.stdin.flush()
    return receive(child)


def locate(frame, name, op):
    (target,) = [
        c for c in frame["controls"] if c["name"] == name and op in c["actions"]
    ]
    return target


def click(control):
    x, y, w, h = control["rect"]
    return f"click {x + w // 2} {y + h // 2}"


def execute(kind, mode, out, i, port, xid):
    fields = FIELDS.get(kind, ["Search"])
    values = ["Rome", "Hazel", "Pine"] if len(fields) > 1 else ["Hazel"]
    buttons = (
        ["Search", "Details", "Preview", "Finish"]
        if kind == "Wizard"
        else ["Apply" if kind in FIELDS else "Search"]
    )
    plan = [("set_text", name, value) for name, value in zip(fields, values)] + [
        ("invoke", name, None) for name in buttons
    ]
    params = {"stdin": sp.PIPE, "stdout": sp.PIPE, "text": True}
    env = dict(os.environ, PILOT_LOCAL_AX_ONLY="1", PILOT_AX_TRANSITIONS="1")
    env.pop("PILOT_AX_BACKGROUND", None)
    pre = now()
    start = pre
    setup = None
    try:
        with ExitStack() as stack:
            cmd = [BIN / "pilot-cli", "--local", xid]
            if mode == "dp":
                cmd.append("--write")
            ax = stack.enter_context(sp.Popen([*cmd, "session"], env=env, **params))

            def exchange(req):
                reply = json.loads(send(ax, json.dumps(req)))
                if not reply["ok"]:
                    raise RuntimeError(reply.get("error", "unknown"))
                return reply

            def observe():
                return exchange({"op": "observe", "controls_only": True})

            frame = observe()
            if frame["window"]["title"] != "FixtureApp":
                raise RuntimeError("wrong window")
            if mode == "mini":
                pid = str(frame["window"]["pid"])
                mini = stack.enter_context(sp.Popen(["mini71742/run", pid], **params))
                if receive(mini) != "READY":
                    raise RuntimeError("not ready")
                # FixtureApp replaces the button in place on every transition.
                button = click(locate(frame, buttons[0], "invoke"))
                lines = []
                for name, value in zip(fields, values):
                    lines.extend(
                        [
                            click(locate(frame, name, "set_text")),
                            "type " + json.dumps(value),
                        ]
                    )
                lines.extend([button] * len(buttons))
            start = now()
            setup = round((start - pre) * 1000, 1)
            if mode == "mini":
                for line in lines:
                    if send(mini, line) != "OK":
                        raise RuntimeError("command failed")
            else:
                for index, (op, name, value) in enumerate(plan):
                    if index:
                        frame = observe()
                    target = locate(frame, name, op)
                    req = {"op": op, "id": target["id"], "frame": frame["frame"]}
                    if value is not None:
                        req["value"] = value
                    exchange(req)
            elapsed = round((now() - start) * 1000, 1)
        return start, setup, {"elapsed_ms": elapsed}, 0, True
    except (RuntimeError, ValueError, TimeoutError, BrokenPipeError) as exc:
        return start, setup, {"error": str(exc)}, 0, False


if __name__ == "__main__":
    fixture = Path("mini71742/FixtureApp.app").resolve()
    folder = Path(tempfile.mkdtemp(prefix="mini-pair-", dir=".")).resolve()
    for idx, kind in enumerate(sys.argv[1:] or ["Single", "Form", "Triple", "Wizard"]):
        out = folder / kind
        out.mkdir()
        for n in range(1, int(os.environ.get("FLOW_TRIALS", "4")) + 1):
            modes = ("dp", "mini") if (n + idx) % 4 in (0, 1) else ("mini", "dp")
            for engine in modes:
                run(kind, engine, out, n, 0, fixture, executor=execute)
