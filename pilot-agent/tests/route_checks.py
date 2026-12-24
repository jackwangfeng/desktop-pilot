"""Black-box routing checks. Usage: python3 route_checks.py PATH_TO_PILOT_AGENT

Runs the real agent beside a mock pilot-cli in a temporary directory. No desktop,
browser or network is used. Exits 1 if any check fails.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

XID = 42
ROUTE = {"ok": True, "scope": "web", "xid": XID, "context": "A" * 43 + "=",
         "title": "Form", "pid": 11, "process_started": 123}
OTHER_CONTEXT = "B" * 42 + "A="
TASK = {"goal": "Fill City with Oslo then Apply",
        "allow": {"set_text": ["City"], "invoke": ["Apply"]},
        "expect": {"name": "Completed", "role": "label"}}
MODEL = {"provider": "replay", "actions": [
    {"op": "set_text", "name": "City", "value": "Oslo"},
    {"op": "invoke", "name": "Apply"}]}
WRITES = ("set_text", "invoke", "click", "insert_text", "replace_text", "replace_input")
MODES = {"--auto-window": "auto", "--web-window": "web-only"}

MOCK = r'''
import json, os, sys
root = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(root, "scenario.json")) as f:
    plan = json.load(f)
def log(entry):
    with open(os.path.join(root, "log.jsonl"), "a") as f:
        f.write(json.dumps(entry) + "\n")
def send(reply):
    print(reply if isinstance(reply, str) else json.dumps(reply), flush=True)
log({"argv": sys.argv[1:]})
route = plan["route"]
frame, count, invoked = None, 0, False
for line in sys.stdin:
    if line.strip() == "quit":
        break
    req = json.loads(line)
    log({"req": req})
    op = req.get("op")
    fault = plan.get("after_invoke" if invoked else op)
    if fault == "exit" or (op == "route" and route == "exit"):
        sys.exit(0)
    if op == "route":
        send(route)
    elif fault is not None:
        send(fault)
    elif op == "observe":
        count += 1
        frame = "frame-%d" % count
        rows = [("h", "Workspace", "label", []), ("c", "City", "text", ["set_text"]),
                ("a", "Apply", "push-button", ["invoke"]),
                ("r", "Completed" if invoked else "Waiting", "label", [])]
        send({"ok": True, "scope": route.get("scope"), "frame": frame, "writable": True,
              "window": {"xid": route.get("xid"), "pid": route.get("pid"),
                         "process_started": route.get("process_started"),
                         "title": "Form", "rect": [0, 0, 800, 600]},
              "controls": [{"id": i, "name": n, "role": r, "actions": a, "enabled": True,
                            "checked": False, "rect": [10, 10 + 40 * k, 100, 30]}
                           for k, (i, n, r, a) in enumerate(rows)]})
    elif op in ("set_text", "invoke"):
        good = "--write" in sys.argv and frame is not None and req.get("frame") == frame
        good = good and req.get("id") == ("c" if op == "set_text" else "a")
        frame = None
        if not good:
            send({"ok": False, "error": "expired_frame"})
        elif op == "invoke":
            invoked = True
            send({"ok": True, "posted": True})
        else:
            send({"ok": True, "verified": True})
    elif op == "handoff":
        send({"ok": True, "revoked": True})
    else:
        send({"ok": False, "error": "invalid_action"})
'''


class Lab:
    """One case: its own copy of the agent, mock, task files and log."""

    def __init__(self, stage, root):
        self.root = root
        root.mkdir()
        for name in ("pilot-agent", "pilot-cli"):
            os.link(stage / name, root / name)
        (root / "task.json").write_text(json.dumps(TASK))
        (root / "model.json").write_text(json.dumps(MODEL))
        (root / "values.json").write_text(json.dumps({"City": "Oslo"}))

    def run(self, args, route=ROUTE, **faults):
        """Return (report, launches, requests) for this run only."""
        log = self.root / "log.jsonl"
        log.write_text("")
        (self.root / "scenario.json").write_text(json.dumps({"route": route, **faults}))
        done = subprocess.run([str(self.root / "pilot-agent"), *map(str, args)],
                              cwd=self.root, stdin=subprocess.DEVNULL, capture_output=True,
                              text=True, timeout=40)
        try:
            report = json.loads(done.stdout)
        except ValueError:
            raise AssertionError(f"not JSON: rc={done.returncode} {done.stdout[-300:]!r} "
                                 f"{done.stderr[-300:]!r}") from None
        need((done.returncode == 0) == (report.get("ok") is True),
             f"exit code {done.returncode} disagrees with {report}")
        rows = [json.loads(x) for x in log.read_text().splitlines()]
        return (report, [r["argv"] for r in rows if "argv" in r],
                [r["req"] for r in rows if "req" in r])

    def key(self, route=ROUTE):
        report, launches, requests = self.run(["--inspect-window", XID], route)
        need(report.get("ok") is True, f"inspect failed: {report}")
        need(report.get("scope") == route["scope"], f"inspect scope: {report}")
        key = report.get("target_key")
        need(isinstance(key, str) and re.fullmatch(r"[0-9a-fA-F]+", key), f"bad key: {report}")
        need(launches == [["--app", "auto", str(XID), "session"]], f"inspect argv: {launches}")
        need(requests == [{"op": "route"}], f"inspect requests: {requests}")
        return key

    def act(self, key, target="--auto-window", flags=(), skills=False, **scenario):
        head = ["task.json", "model.json"]
        if skills:
            head += ["--skills", "skills", "values.json", "--anchor", "label", "Workspace",
                     "--request-id", "route-check-1"]
        return self.run([*head, *flags, "--write", "--target-key", key, target, XID], **scenario)


def need(ok, message):
    if not ok:
        raise AssertionError(message)


def writes(requests):
    return [r["op"] for r in requests if r.get("op") in WRITES]


def once(launches, target):
    expected = [["--app", MODES[target], str(XID), "--write", "session"]]
    need(launches == expected, f"expected one launch {expected}, got {launches}")


def refused(result, target, error=None):
    report, launches, requests = result
    need(report.get("ok") is False, f"must fail: {report}")
    need(error is None or report.get("error") == error, f"expected {error}: {report}")
    need(not writes(requests), f"wrote before refusing: {writes(requests)}")
    once(launches, target)


CASES = {}


def case(name, function, *args, **kwargs):
    need(name not in CASES, f"duplicate case {name}")
    CASES[name] = lambda lab: function(lab, *args, **kwargs)


def success(lab, target, skills):
    # Without this control, an agent that rejects everything would pass the rest.
    report, launches, requests = lab.act(lab.key(), target, skills=skills)
    need(report.get("ok") is True, f"valid run failed: {report}")
    need(report["capabilities"]["scope"] == "web", f"scope: {report}")
    need(requests[0] == {"op": "route"}, f"first request: {requests[0]}")
    need(writes(requests) == ["set_text", "invoke"], f"writes: {writes(requests)}")
    need(next(r for r in requests if r["op"] == "set_text")["value"] == "Oslo", "wrong value")
    once(launches, target)


def keys(lab):
    first = lab.key()
    need(first == lab.key(), "same target gave two keys")
    need(first != lab.key({**ROUTE, "context": OTHER_CONTEXT}), "context is not in the key")


def changed(lab, target, change):
    refused(lab.act(lab.key(), target, route={**ROUTE, **change}), target, "target_changed")


def switched(lab, before, after):
    # The error name is not specified here. A write or a second launch is still wrong.
    key = lab.key({**ROUTE, "scope": before})
    refused(lab.act(key, route={**ROUTE, "scope": after}), "--auto-window")


def unsupported(lab, target, flags, skills):
    key = lab.key()
    report, launches, _ = lab.act(key, target, flags, skills)
    need(report.get("error") == "unsupported_web_mode", f"expected unsupported_web_mode: {report}")
    # Both forms are rejected while parsing.
    need(not launches, f"must be rejected before any launch: {launches}")


def after_submit(lab, target, fault):
    report, launches, requests = lab.act(lab.key(), target, after_invoke=fault)
    need(report.get("ok") is False and report.get("error") == "outcome_unknown",
         f"expected outcome_unknown: {report}")
    need(writes(requests) == ["set_text", "invoke"], f"writes: {writes(requests)}")
    once(launches, target)


def failure(lab, target, scope, stage, fault):
    route = {**ROUTE, "scope": scope}
    scenario = {"route": fault} if stage == "route" else {"route": route, stage: fault}
    refused(lab.act(lab.key(route), target, **scenario), target)


def inspect_failure(lab, fault):
    report, launches, requests = lab.run(["--inspect-window", XID], route=fault)
    need(report.get("ok") is False, f"must fail: {report}")
    need(launches == [["--app", "auto", str(XID), "session"]], f"launches: {launches}")
    need(not writes(requests), "inspect wrote")


def error(name):
    return {"ok": False, "error": name}


ERRORS = ["invalid_action", "stale_controls", "user_takeover", "window_changed",
          "ambiguous_window", "window_unavailable", "accessibility_denied",
          "screen_recording_denied", "stopped", "unsupported_browser", "never_seen_error"]
BROKEN = {
    "not_json": "oops",
    "exit": "exit",
    "wrong_xid": {**ROUTE, "xid": XID + 1},
    "unknown_scope": {**ROUTE, "scope": "desktop"},
    "no_context": {k: v for k, v in ROUTE.items() if k != "context"},
    "short_context": {**ROUTE, "context": "AAAA"},
}

case("0 key is stable and covers context", keys)
for mode in MODES:
    for with_skills in (False, True):
        case(f"0 valid run {mode} skills={with_skills}", success, mode, with_skills)
    for label, delta in {"title": {"title": "Other record"}, "context": {"context": OTHER_CONTEXT}, "pid": {"pid": 12},
                         "process_started": {"process_started": 124}}.items():
        case(f"2 {label} changed {mode}", changed, mode, delta)
    for flag in ("--images", "--background"):
        case(f"4 {flag} {mode}", unsupported, mode, [flag], False)
    case(f"4 --recover-fields {mode}", unsupported, mode, ["--recover-fields"], True)
    for name in ("window_changed", "stale_controls", "user_takeover"):
        case(f"5 submit then {name} {mode}", after_submit, mode, error(name))
    case(f"5 submit then CLI exits {mode}", after_submit, mode, "exit")
    for name in ERRORS:
        case(f"6 route {name} {mode}", failure, mode, "web", "route", error(name))
        case(f"6 observe {name} {mode}", failure, mode, "web", "observe", error(name))
    for name, reply in BROKEN.items():
        case(f"6 route {name} {mode}", failure, mode, "web", "route", reply)
case("2 web became application", switched, "web", "application")
case("2 application became web", switched, "application", "web")
for name in ("window_changed", "stale_controls", "window_unavailable"):
    case(f"6 native observe {name}", failure, "--auto-window", "application", "observe", error(name))
for name in ERRORS:
    case(f"6 inspect {name}", inspect_failure, error(name))
for name, reply in BROKEN.items():
    case(f"6 inspect {name}", inspect_failure, reply)


def check(agent, workers=8):
    """Return {case name: failure text or None}."""
    with tempfile.TemporaryDirectory(prefix="route-checks-") as tmp:
        tmp = Path(tmp)
        stage = tmp / "stage"
        stage.mkdir()
        shutil.copy2(agent, stage / "pilot-agent")
        (stage / "pilot-cli").write_text(f"#!{sys.executable}\n{MOCK}")
        for name in ("pilot-agent", "pilot-cli"):
            (stage / name).chmod(0o755)

        def one(item):
            index, (name, function) = item
            try:
                function(Lab(stage, tmp / str(index)))
            except Exception as e:  # report every case, including timeouts
                return name, f"{type(e).__name__}: {e}"
            return name, None

        with ThreadPoolExecutor(workers) as pool:
            return dict(pool.map(one, enumerate(CASES.items())))


def main():
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        raise SystemExit(__doc__)
    results = check(Path(sys.argv[1]).resolve())
    for name, problem in results.items():
        print("FAIL" if problem else "ok  ", name, problem or "")
    failed = sum(p is not None for p in results.values())
    print(f"{len(results) - failed}/{len(results)} passed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
