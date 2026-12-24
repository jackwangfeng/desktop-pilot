"""Validate the paired Mac runs and save timing rows without session logs."""

import csv
import json
import statistics
import sys
from pathlib import Path

KINDS = ("Single", "Form", "Triple", "Wizard")
ENGINES = ("dp", "mini")


def read(path, phase):
    rows = {}
    for line in Path(path).read_text().splitlines():
        if not line.startswith('{"kind":'):
            continue
        row = json.loads(line)
        key = row["kind"], row["mode"], row["trial"]
        if key in rows or row["passed"] and not row["verified"]:
            raise ValueError(key)
        if row["verified"] and not (row["app_ms"] and row["app_ms"] > 0):
            raise ValueError("missing callback time")
        # Mini reports fast steps, not total calls including reflection.
        count = row.pop("model_turns")
        row["dp_requests"] = count if phase == "model" and row["mode"] == "dp" else None
        row["mini_fast_steps"] = (
            count if phase == "model" and row["mode"] == "mini" else None
        )
        rows[key] = {"phase": phase, **row}
    expected = {
        (kind, mode, n)
        for i, kind in enumerate(KINDS)
        for mode in ENGINES
        for n in (range(1, 5) if phase == "executor" else [1 + i % 2])
    }
    if set(rows) != expected:
        raise ValueError(f"unpaired rows {set(rows) ^ expected}")
    return list(rows.values())


def summarize(rows):
    for kind in KINDS:
        for mode in ENGINES:
            group = [r for r in rows if r["kind"] == kind and r["mode"] == mode]
            ms = [r["app_ms"] for r in group if r["passed"]]
            print(
                rows[0]["phase"],
                kind,
                mode,
                f"{len(ms)}/{len(group)}",
                statistics.median(ms) if ms else "n/a",
            )


if __name__ == "__main__":
    first = read(sys.argv[1], "executor")
    second = read(sys.argv[2], "model")
    for batch in (first, second):
        summarize(batch)
    with Path(sys.argv[3]).open("x", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(first[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(first + second)
