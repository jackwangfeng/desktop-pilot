"""Validate mac_memory.py output and export timings without user content."""
import csv
import json
import sys
from pathlib import Path


def read(log):
    rows = {}
    pending = None
    for line in Path(log).read_text().splitlines():
        if line.startswith(("memory {", "metrics {")):
            if pending is not None:
                raise ValueError("two sets of metrics for one trial")
            label, text = line.split(" ", 1)
            pending = label, json.loads(text)
        if not line.startswith('{"kind":'):
            continue
        data = json.loads(line)
        mini = data["mode"] == "memory"
        trial = data["trial"]
        key = data["kind"], trial, mini
        if trial not in range(3) or key in rows or pending is None:
            raise ValueError(key)
        label, stats = pending
        pending = None
        if mini != (label == "memory"):
            raise ValueError(key)
        if data["passed"] and not (data["verified"] and data["app_ms"] > 0):
            raise ValueError(key)
        if not mini and trial and (data["mode"] != "replay" or data["model_turns"]):
            raise ValueError("unexpected model use on replay")
        rows[key] = {
            "kind": data["kind"],
            "trial": trial,
            "layout": "moved" if trial == 2 else "original",
            "mode": data["mode"],
            "passed": data["passed"],
            "verified": data["verified"],
            "app_ms": data["app_ms"],
            "setup_ms": data["setup_ms"],
            "return_ms": data["return_ms"],
            "restored": stats.get("restored"),
            "mini_fast_calls": stats.get("fast"),
            "mini_reflect_calls": stats.get("reflect"),
            "dp_requests": None if mini else data["model_turns"],
            "dp_reviews": stats.get("reviews"),
            "error": data["error"],
        }
    if not rows or pending is not None:
        raise ValueError("missing result")
    for kind in {k[0] for k in rows}:
        learned = rows[kind, 0, False]["passed"]
        for trial in range(3):
            if (kind, trial, True) not in rows or (learned and (kind, trial, False) not in rows):
                raise ValueError(f"missing trial {kind} {trial}")
    return list(rows.values())


if __name__ == "__main__":
    records = read(sys.argv[1])
    with open(sys.argv[2], "w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=records[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(records)
