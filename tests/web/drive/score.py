"""Compare a separate native Drive run with previously scored public tasks."""

import csv
import json
import sys
from pathlib import Path
from statistics import median

root, baseline = map(Path, sys.argv[1:])
with baseline.open(encoding="utf-8-sig") as stream:
    reference = {}
    for record in csv.DictReader(stream):
        if record["suite"] == "web":
            reference.setdefault(record["task"], record)

traces = {}
for path in (root / "runs").glob("*.jsonl"):
    events = [json.loads(line) for line in path.read_text().splitlines()]
    if not events:
        continue
    assert events[0]["mode"] == "drive"
    context = next((e["context"] for e in events if e["type"] == "turn"), "")
    matches = [
        name
        for name, r in reference.items()
        if context.startswith("Task: " + r["goal"])
    ]
    if len(matches) == 1:
        assert matches[0] not in traces
        traces[matches[0]] = events

rows = []
dispatch = []
for path in sorted(root.glob("*/result.json")):
    data = json.loads(path.read_text())
    task = data["task"]
    old = reference[task]
    assert old["goal"] == data["goal"] and old["url"] == data["url"]
    ok = data["verified"]
    if ok:
        assert data["samples"][-1][1] and data["final_path"] == old["url"]
    events = traces.get(task, [])
    actions = [
        e
        for e in events
        if e["type"] == "timing"
        and e["command"].split()[0] in ("click", "type", "key", "scroll", "drag")
    ]
    dispatch.extend(
        e["clocks"]["dispatch"]
        for e in actions
        if e["clocks"].get("dispatch") is not None
    )
    rows.append(
        {
            "task": task,
            "drive_ok": int(ok),
            "drive_state_ms": data["samples"][-1][0] if ok else "",
            "drive_controller_ms": data.get("elapsed_ms", ""),
            "drive_status": data.get("status", "error"),
            "dp_prior_ms": old["dp_state_ms"],
            "ff_brain_prior_ms": old["ff_state_ms"],
            "drive_commands": json.dumps([e["command"] for e in actions]),
            "drive_state_changes": json.dumps(data["samples"]),
            "goal": data["goal"],
        }
    )
assert rows
with (root / "results.csv").open("w", encoding="utf-8-sig", newline="") as stream:
    writer = csv.DictWriter(stream, fieldnames=rows[0])
    writer.writeheader()
    writer.writerows(rows)
both = [
    row
    for row in rows
    if row["drive_ok"] and row["dp_prior_ms"] and row["ff_brain_prior_ms"]
]
print(
    "Drive success",
    sum(r["drive_ok"] for r in rows),
    "/",
    len(rows),
    "shared",
    len(both),
)
if both:
    for key in ("drive_state_ms", "dp_prior_ms", "ff_brain_prior_ms"):
        print(key, median(int(r[key]) for r in both))
if dispatch:
    print("Brain dispatch, n/median ms", len(dispatch), median(dispatch))
