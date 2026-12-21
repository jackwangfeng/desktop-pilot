"""Recheck paired initial pixels and score recorded page events."""

import csv
import hashlib
import json
import sys
from pathlib import Path

from pages import page


def score(folders):
    pairs = {}
    for root in folders:
        for path in sorted(root.glob("*/result.json")):
            r = json.loads(path.read_text())
            task, seed, engine = r["task"], r["seed"], r["engine"]
            if task == "selenium":
                expected = ["Cedar", "Maple"]
                ok = r.get("ocr") == expected
            else:
                goal, expected, _ = page(task, int(seed))
                if goal != r["goal"]:
                    raise ValueError(path)
                ok = [e["data"] for e in r["events"]] == [expected]
            if expected != r["expected"] or ok != r["verified"]:
                raise ValueError(path)
            digest = hashlib.sha256((path.parent / "00.png").read_bytes()).hexdigest()
            pair = pairs.setdefault((task, seed), {})
            if engine in pair:
                raise ValueError("duplicate trial")
            pair[engine] = (digest, r)
    if not pairs:
        raise ValueError("no trials")
    for (task, seed), pair in pairs.items():
        if (
            set(pair) != {"dp", "ff"}
            or pair["dp"][0] != pair["ff"][0]
            or pair["dp"][1]["goal"] != pair["ff"][1]["goal"]
        ):
            raise ValueError(f"unmatched {task} {seed}")
        for engine, (digest, r) in pair.items():
            ms = r["events"][0]["ms"] if r["verified"] and r["events"] else ""
            yield [
                task,
                seed,
                engine,
                int(r["verified"]),
                ms,
                r.get("elapsed_ms", ""),
                r.get("status", "error"),
                r["goal"],
                digest,
            ]


if __name__ == "__main__":
    rows = list(score(map(Path, sys.argv[1:])))
    writer = csv.writer(sys.stdout)
    writer.writerow(
        [
            "task",
            "seed",
            "engine",
            "verified",
            "correct_post_ms",
            "controller_ms",
            "status",
            "goal",
            "initial_png_sha256",
        ]
    )
    writer.writerows(rows)
