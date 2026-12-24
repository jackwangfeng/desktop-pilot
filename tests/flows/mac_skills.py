"""Mac lab: learn once, reuse the identical skill in ordinary and warm processes."""

import json
import os
import signal
import subprocess as sp
import sys
import time
from pathlib import Path

from mac_routines import check_events, goal, now, validate_positions

FIELDS = {
    "Pair": ["City Search", "Team Search"],
    "Form": ["City", "Team"],
    "Triple": ["City Search", "Team Search", "Item Search"],
}
ROOT = Path.cwd()
CLI = "/Applications/DesktopPilot.app/Contents/MacOS/pilot-cli"
BIN = ROOT / "pilot-agent/target/release"


def execute(kind, mode, out, i, port, xid):
    key = str(i) + mode
    fields = FIELDS.get(kind, ["Search"])
    params = dict(
        zip(fields, ["Rome", "Hazel", "Pine"] if len(fields) > 1 else ["Hazel"])
    )
    actions = ["Apply"] if kind in FIELDS else ["Search"]
    if kind in ("Steps", "Wizard"):
        actions += ["Details", "Preview", "Finish"]
    task = {
        "goal": goal(kind),
        "allow": {"set_text": fields, "invoke": actions},
        "expect": {"role": "label", "name": "Completed"},
    }
    skill = out / "skill.json"
    setup = None
    if mode == "warm":
        req = {"task": task, "skill": json.loads(skill.read_text()), "values": params}
        line = json.dumps(req) + "\n"
        pre = now()
        with sp.Popen(
            [BIN / "warm_form", xid, "skill", "--write"],
            stdin=sp.PIPE,
            stdout=sp.PIPE,
            stderr=sp.PIPE,
            text=True,
            env=dict(os.environ, PILOT_LOCAL_AX_ONLY="1"),
        ) as proc:
            if proc.stdout.readline().strip() != "READY":
                raise RuntimeError(proc.stderr.read()[:160])
            start = now()
            setup = round((start - pre) * 1000, 1)
            try:
                report, err = proc.communicate(line, timeout=30)
            except sp.TimeoutExpired:
                proc.kill()
                raise
    else:
        (out / "task").write_text(json.dumps(task))
        if i:
            (out / "values").write_text(json.dumps(params))
            opts = ["--skill", "skill.json", "values"]
        else:
            (out / "model").write_text(
                json.dumps({"provider": "openai", "model": "coder390", "port": port})
            )
            opts = ["model", "--learn", "skill.json", "label", fields[0]]
        start = now()
        ret = sp.run(
            [BIN / "pilot-agent", "task", *opts, "--write", "--window", xid],
            cwd=out,
            capture_output=True,
            text=True,
            timeout=55,
            check=False,
        )
        report, err = ret.stdout, ret.stderr
        (out / "model").unlink(missing_ok=True)
    (out / key).write_text(report)
    (out / (key + ".err")).write_text(err)
    data = json.loads(report)
    turns = sum(step["model_ms"] > 0 for step in data["steps"])
    ok = data["ok"] and (
        not turns if i else data.get("skill_saved") and skill.is_file()
    )
    return start, setup, data, turns, ok


def run(kind, mode, out, i, port, fixture, executor=execute, expected_value=None, check=check_events):
    stamp = out / f"{i}{mode}.events"
    if (
        sp.run(["pgrep", "-x", "FixtureApp"], stdout=sp.DEVNULL, check=False).returncode
        != 1
    ):
        raise RuntimeError("FixtureApp already running")
    sp.run(
        [
            "open",
            "-n",
            "--env",
            "FLOW_KIND=" + kind,
            "--env",
            "FLOW_WIZARD_VARIANT=" + os.environ.get("FLOW_WIZARD_VARIANT", ""),
            "--env",
            "FLOW_SHIFT=" + str(int(i > 0 and i % 2 == 0)),
            "--env",
            "FLOW_RECOVERY_TEST=" + os.environ.get("FLOW_RECOVERY_TEST", ""),
            "--env",
            "FLOW_LOG=" + str(stamp),
            fixture,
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
        listed = json.loads(sp.check_output([CLI, "--local", "list_windows"]))
        (window,) = [
            w
            for w in listed["windows"]
            if w["app"] == "FixtureApp" and w["fits"] and int(w["pid"]) == pid
        ]
        start, setup, data, turns, ok = executor(
            kind, mode, out, i, port, str(window["xid"])
        )
        time.sleep(0.15)
        verified, ms = check(stamp, kind, start, expected_value)
        row = {
            "kind": kind,
            "mode": mode,
            "trial": i,
            "variant": "learn" if not i else ("layout" if i % 2 == 0 else "same"),
            "verified": verified,
            "passed": bool(ok and verified),
            "app_ms": ms,
            "setup_ms": setup,
            "return_ms": data.get("elapsed_ms"),
            "model_turns": turns,
            "error": data.get("error"),
        }
        print(json.dumps(row), flush=True)
        return row["passed"]
    finally:
        if owns():
            os.kill(pid, signal.SIGTERM)
        time.sleep(0.35)


if __name__ == "__main__":
    port = int(sys.argv[1])
    fixture = Path(sys.argv[2]).resolve()
    batch = Path(sys.argv[3]).resolve()
    for kind in sys.argv[4:] or ["Pair", "Steps", "Form", "Single", "Wizard", "Triple"]:
        out = batch / kind
        out.mkdir()
        if not run(kind, "ordinary", out, 0, port, fixture):
            continue
        for i in range(1, 5):
            for mode in ["ordinary", "warm"] if i in (1, 4) else ["warm", "ordinary"]:
                run(kind, mode, out, i, port, fixture)
