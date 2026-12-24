"""Exercise the real staged Rust player against a fresh foreground fixture."""

import json
import os
import subprocess as sp
import sys
import tempfile
from pathlib import Path

from mac_routines import goal, now
from mac_skills import BIN, run
from score_wizard import STEPS, score_file


def replay(kind, mode, out, i, port, xid):
    expect = {"name": "Completed", "role": "label"}
    task = {
        "goal": goal(kind),
        "allow": {"set_text": ["Search"], "invoke": STEPS},
        "expect": expect,
    }
    skill = {
        "version": 2,
        "scope": "window",
        "anchor": {"role": "label", "name": "Search"},
        "expect": expect,
        "steps": [{"op": "set_text", "name": "Search", "role": "text"}]
        + [{"op": "invoke", "name": button, "role": "push-button"} for button in STEPS],
    }
    before = now()
    with sp.Popen(
        [BIN / "pilot-resident", "0", "offline", "--write"],
        stdin=sp.PIPE,
        stdout=sp.PIPE,
        text=True,
    ) as child:

        def ask(op, **params):
            print(
                json.dumps({"op": op, "window": int(xid), **params}),
                file=child.stdin,
                flush=True,
            )
            return json.loads(child.stdout.readline())

        prepared = ask("prepare")
        start = now()
        result = (
            ask("replay", task=task, skill=skill, values={"Search": "Hazel"})
            if prepared.get("ready")
            else prepared
        )
        stamp = out / f"{i}{mode}.events"
        report = score_file(stamp, "Hazel", start)
        print(
            "details",
            json.dumps({"score": report, "steps": result.get("steps")}),
            flush=True,
        )
        return (
            start,
            round(1000 * (start - before), 1),
            result,
            result.get("requests"),
            bool(result.get("ok") and report["passed"]),
        )


if __name__ == "__main__":
    folder = Path(tempfile.mkdtemp(prefix="wizard-", dir=".")).resolve()
    print(folder, flush=True)
    for variant in sys.argv[2:] or ["fixed", "move", "delay"]:
        os.environ["FLOW_WIZARD_VARIANT"] = "" if variant == "fixed" else variant
        for n in range(1, int(sys.argv[1]) + 1):
            run(
                "Wizard",
                variant,
                folder,
                n,
                0,
                Path("mini71742/FixtureApp.app").resolve(),
                executor=replay,
            )
