"""Run paired Mac tasks through the same resident process for each button policy."""

import json
import os
import subprocess as sp
import sys
from pathlib import Path

from mac_skills import BIN, FIELDS, goal, now, run


def suite(port, fixture, root, kinds, buttons):
    env = dict(
        os.environ, PILOT_LOCAL_AX_ONLY="1", PILOT_FORM_STAGES=json.dumps(buttons)
    )
    with sp.Popen(
        [BIN / "pilot-resident", str(port), "coder390", "--write"],
        env=env,
        stdin=sp.PIPE,
        stdout=sp.PIPE,
        text=True,
    ) as proc:

        def send(request):
            print(json.dumps(request), file=proc.stdin, flush=True)
            return json.loads(proc.stdout.readline())

        def execute(kind, mode, out, i, port, xid):
            fields = FIELDS.get(kind, ["Search"])
            task = {
                "goal": goal(kind),
                "allow": {"set_text": fields, "invoke": buttons},
                "expect": {"role": "label", "name": "Completed"},
            }
            req = {"window": int(xid), "task": task}
            skill = out / "skill.json"
            if i:
                params = dict(
                    zip(
                        fields,
                        ["Rome", "Hazel", "Pine"] if len(fields) > 1 else ["Hazel"],
                    )
                )
                req.update(
                    op="replay", values=params, skill=json.loads(skill.read_text())
                )
            else:
                req.update(op="learn", role="label", anchor=fields[0])
            pre = now()
            ready = send({"op": "prepare", "window": int(xid)})
            if not ready.get("ready"):
                raise RuntimeError(ready)
            start = now()
            data = send(req)
            (out / str(i)).write_text(json.dumps(data))
            if not i and data.get("ok"):
                skill.write_text(json.dumps(data["skill"]))
            return (
                start,
                round((start - pre) * 1000, 1),
                data,
                data.get("requests"),
                data.get("ok") and data["requests"] == int(not i),
            )

        try:
            for kind in kinds:
                out = root / kind
                out.mkdir()
                if (
                    run(kind, "resident", out, 0, port, fixture, execute)
                    and "--learn-only" not in sys.argv
                ):
                    for i in range(1, 5):
                        run(kind, "resident", out, i, port, fixture, execute)
        finally:
            proc.stdin.close()


if __name__ == "__main__":
    groups = [
        (["Triple", "Pair", "Form"], ["Apply"]),
        (["Steps", "Wizard"], ["Search", "Details", "Preview", "Finish"]),
        (["Single"], ["Search"]),
    ]
    requested = set(sys.argv[4:]) - {"--learn-only"}
    if requested - {k for cases, _ in groups for k in cases}:
        raise ValueError("unknown case")
    for cases, buttons in groups:
        selected = [k for k in cases if not requested or k in requested]
        if selected:
            suite(
                int(sys.argv[1]),
                Path(sys.argv[2]).resolve(),
                Path(sys.argv[3]).resolve(),
                selected,
                buttons,
            )
