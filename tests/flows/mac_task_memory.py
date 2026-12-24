"""Mac lab. Compare no prior task, history only, then automatic catalog routing."""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from mac_routines import goal, now
from mac_skills import FIELDS, run

port = int(sys.argv[1])
binary = Path(sys.argv[2]).resolve()
root = Path(tempfile.mkdtemp(prefix="task-memory-")).resolve()
print(root, flush=True)


def inputs(kind, trial):
    city, team, item = DATA[trial]
    original = goal(kind)
    for before, after in zip(DATA[0], (city, team, item)):
        original = original.replace(before, after)
    return original, ([city, team, item][:len(FIELDS[kind])] if kind in FIELDS else [team])


DATA = [("Rome", "Hazel", "Pine")] * 3 + [
    ("Oslo", "Maple", "Desk"), ("Lima", "Cedar", "Lamp"), ("成都", "松江", "雨伞")
]


def execute(kind, mode, out, i, port, xid):
    fields = FIELDS.get(kind, ["Search"])
    buttons = ["Apply"] if kind in FIELDS else ["Search"]
    if kind == "Wizard":
        buttons += ["Details", "Preview", "Finish"]
    text, values = inputs(kind, i)
    task = dict(goal=text, allow=dict(set_text=fields, invoke=buttons),
                expect=dict(name="Completed", role="label"))
    model = dict(provider="adaptive", model="coder390", port=port)
    for name, obj in (("task", task), ("model", model), ("values", dict(zip(fields, values)))):
        (out / name).write_text(json.dumps(obj))
    # Separate catalogs force model decisions in both first rounds.
    catalog = root / ("cold" if i == 0 else "shared")
    args = [binary, "--memory", root / "db", "task", "model" if i < 2 else "offline",
            "--skills", catalog, "values", "--anchor", "label", fields[0], "--write", "--window", xid]
    start = now()
    ret = subprocess.run(args, cwd=out, capture_output=True, text=True, timeout=70, check=False)
    report = json.loads(ret.stdout)
    (out / (mode + ".json")).write_text(ret.stdout)
    prior = report.get("memory", {}).get("previous_successes")
    turns = report.get("requests")
    ok = report["ok"] and prior == i and (report.get("skill_saved") if i < 2 else
                                         report.get("skill_mode") == "replay" and turns == 0)
    return start, None, report, turns, ok


passed = True
for i, phase in enumerate(("cold", "history", "catalog", "move", "delay", "chinese")):
    os.environ["FLOW_WIZARD_VARIANT"] = phase if phase in ("move", "delay") else ""
    for name in ("Single", "Form", "Triple", "Wizard"):
        folder = root / name
        folder.mkdir(exist_ok=True)
        ok = run(name, phase, folder, i, port, Path("mini71742/FixtureApp.app").resolve(),
                 executor=execute, expected_value="|".join(inputs(name, i)[1]))
        passed &= ok
sys.exit(0 if passed else 1)
