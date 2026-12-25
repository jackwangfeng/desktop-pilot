"""Isolated negative test. A deliberately selected persistent button logs exactly once."""
import json
import os
from pathlib import Path
import subprocess as sp
import sys

from mac_three import CLI, cases, now, send, trial


def persistent_button(pid, case, mode, stack):
    xid, = [w["xid"] for w in json.loads(sp.check_output(
        [CLI, "--app", "list_windows"], timeout=5))["windows"]
        if w["pid"] == pid and w["title"] == "FixtureApp"]
    env = {k:v for k,v in os.environ.items() if not k.startswith("PILOT_")}
    env["PILOT_AX_BUTTON_BUNDLE"] = "ai.freefall.fixture"
    proc = stack.enter_context(sp.Popen([sys.argv[1], "--local", "native-pool", "--write", "session"],
                                         stdin=sp.PIPE, stdout=sp.PIPE, env=env, text=True))
    stack.callback(proc.stdin.close)

    def ask(op, **kw):
        return json.loads(send(proc, json.dumps(dict(op=op, **kw))))

    start = now()
    assert ask("route", xid=xid, pid=pid, title="FixtureApp")["ok"]
    ready = now()
    assert ask("perform_named", action="set_text", name="Search", value=case["values"][0])["ok"]
    first = ask("perform_named", action="invoke", name="Search")
    assert first.get("via") == "focused_key", first
    # The fixture logs Trap without removing it. No AXPress fallback is safe.
    reply = ask("perform_named", action="invoke", name="Trap")
    assert reply.get("error") == "outcome_unknown", reply
    assert ask("observe", controls_only=True)["error"] == "native_route_required"
    return start, ready


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("assertions required")
    root = Path(sys.argv[2]).resolve()
    root.mkdir(mode=0o700)
    sample = next(c for c in cases(904) if c["group"] == "move")
    sample["actions"] = ["Search", "Trap"]
    row = trial(root, 0, sample, "negative", persistent_button)
    assert row["passed"] and row["traps"] == 1, row
    print("outcome_unknown verified, one persistent button invocation, binding closed")
