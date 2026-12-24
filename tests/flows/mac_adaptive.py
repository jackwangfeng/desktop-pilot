"""Run only on an isolated interactive Mac with the signed FixtureApp."""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from mac_routines import goal, now
from mac_skills import BIN, FIELDS, run


def execute(kind, mode, out, i, port, xid):
    fields = FIELDS.get(kind, ["Search"])
    buttons = ["Apply"] if kind in FIELDS else ["Search"]
    if kind == "Wizard":
        buttons += ["Details", "Preview", "Finish"]
    values = ["Rome", "Hazel", "Pine"] if len(fields) > 1 else ["Hazel"]
    task = {
        "goal": goal(kind),
        "allow": {"set_text": fields, "invoke": buttons},
        "expect": {"name": "Completed", "role": "label"},
    }
    model = {"provider": os.environ.get("FLOW_PROVIDER", "adaptive"), "model": "coder390", "port": port}
    for key, data in [("model", model), ("task", task), ("values", dict(zip(fields, values)))]:
        (out / key).write_text(json.dumps(data))
    start = now()
    ret = subprocess.run(
        [BIN / "pilot-agent", "task", "model", "--auto-skill", "skill.json",
         "label", fields[0], "values", "--write", "--window", xid],
        cwd=out, capture_output=True, text=True, timeout=70, check=False,
    )
    report = json.loads(ret.stdout)
    (out / (mode + ".json")).write_text(ret.stdout)
    stats = report.get("adaptive", {})
    print("metrics", json.dumps(stats), flush=True)
    ok = report.get("ok") and (report.get("skill_saved") if not i else report.get("skill_mode") == "replay")
    return start, None, report, stats.get("requests", 0 if i else None), ok


if __name__ == "__main__":
    folder = Path(tempfile.mkdtemp(prefix="adaptive-", dir=".")).resolve()
    print(folder, flush=True)
    for name in sys.argv[2:] or ["Single", "Form", "Triple", "Wizard"]:
        directory = folder / name
        directory.mkdir()
        fixture = Path("mini71742/FixtureApp.app").resolve()
        for trial, phase in [(0, "learn"), (2, "replay")]:
            if not run(name, phase, directory, trial, int(sys.argv[1]), fixture, executor=execute):
                break
