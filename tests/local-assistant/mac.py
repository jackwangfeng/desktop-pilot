"""Only exercise the private Chrome test page. Return WeChat control counts, never values."""

import json
import os
import subprocess as sp
import time
from pathlib import Path

exe = Path("pilot-agent/target/release").resolve()


def call(tool, args, req=None):
    line = (json.dumps(req) + "\n").encode() if req else None
    start = time.perf_counter()
    p = sp.run(
        [exe / tool, *args],
        input=line,
        check=False,
        capture_output=True,
        timeout=12,
        env=dict(os.environ, PILOT_LOCAL_AX_ONLY="1", PILOT_AX_TRANSITIONS="1"),
    )
    if tool == "pilot-agent":
        print(
            "write_ms" if "--write" in args else "preview_ms",
            round((time.perf_counter() - start) * 1000, 1),
        )
    if not p.stdout:
        raise RuntimeError(p.stderr[:120])
    return json.loads(p.stdout)


def windows():
    return call("pilot-cli", ["--local", "list_windows"])["windows"]


def front():
    return sp.check_output(["./front"], text=True).strip()


wechat = {
    int(v)
    for v in sp.run(
        ["pgrep", "-x", "WeChat"], check=False, capture_output=True, text=True
    ).stdout.split()
}
for w in windows():
    if w["pid"] in wechat and w["fits"]:
        info = call(
            "pilot-cli",
            ["--local", str(w["xid"]), "session"],
            {"op": "observe", "controls_only": True},
        )
        print(
            "Wechat",
            info.get("error"),
            len(info.get("controls", [])),
            sum("invoke" in c["actions"] for c in info.get("controls", [])),
        )
for w in windows():
    if w["title"] == "Pilot Assistant Lab":
        print("target", w["rect"], front())
        info = call(
            "pilot-cli",
            ["--local", str(w["xid"]), "session"],
            {"op": "observe", "controls_only": True},
        )
        print(
            "AX",
            info.get("error"),
            len(info.get("controls", [])),
            [
                (c["role"], c["name"], c["actions"], c["enabled"], c["rect"])
                for c in info.get("controls", [])
                if c["name"] in ("城市", "预览")
            ],
        )
        req = {"window": w["xid"], "text": "把城市填成深圳，然后点击预览"}
        plan = call("pilot-agent", ["--assist"], req)
        print("plan", plan)
        expected = "Pilot Assistant Lab 深圳"
        if (
            os.environ.get("ALLOW_INPUT_ONLY") == "1"
            and plan.get("error") == "action_unavailable"
        ):
            req["text"] = "把城市填成深圳"
            expected = "Pilot Assistant Input 深圳"
            plan = call("pilot-agent", ["--assist"], req)
        assert plan.get("preview") and front() == "com.googlecode.iterm2"
        if plan.get("preview"):
            req["preview"] = plan["preview"]
            result = call("pilot-agent", ["--assist", "--write"], req)
            print(result)
            assert result["ok"]
            time.sleep(1.6)
            assert (
                any(q["xid"] == w["xid"] and q["title"] == expected for q in windows())
                and front() == "com.googlecode.iterm2"
            )
            print("verified", expected, front())
        break
else:
    raise RuntimeError("no test page")
