"""Audit complete paired runs, keeping page errors and timeouts in the denominator."""

import csv
import json
from pathlib import Path
from statistics import median
import sys


def load(roots):
    if len({(folder / "frozen.sha256").read_bytes() for folder in roots}) != 1:
        raise ValueError("Do not merge different builds")
    pairs = {}
    for folder in roots:
        with (folder / "results.csv").open() as f:
            for row in csv.DictReader(f):
                key = row["task"], row.get("seed", "")
                pair = pairs.setdefault(key, {})
                engine = row["engine"]
                if engine in pair:
                    raise ValueError(f"Duplicate {key} {engine}")
                name = "-".join(t for t in (*key, engine) if t)
                (file,) = folder.glob(name + ".*/result.json")
                data = json.loads(file.read_text())
                if (
                    data["task"],
                    str(data.get("seed", "")),
                    data["engine"],
                    data["goal"],
                ) != (*key, engine, row["goal"]):
                    raise ValueError(file)
                if bool(int(row["verified"])) != data["verified"]:
                    raise ValueError(file)
                row["check_ms"] = sum(c.get("ms", 0) for c in data.get("checks", []))
                pair[engine] = row
    for key, pair in pairs.items():
        if set(pair) != {"ff", "dp"} or pair["ff"]["goal"] != pair["dp"]["goal"]:
            raise ValueError(f"Unpaired task {key}")
    return pairs


def report(pairs):
    success = {
        engine: sum(int(p[engine]["verified"]) for p in pairs.values())
        for engine in ("dp", "ff")
    }
    common = [
        p for p in pairs.values() if all(r["verified"] == "1" for r in p.values())
    ]
    failed = {
        engine: [key for key, p in pairs.items() if p[engine]["verified"] == "0"]
        for engine in success
    }
    false_done = {
        engine: [
            key for key in failed[engine] if pairs[key][engine]["status"] == "done"
        ]
        for engine in success
    }
    result = {
        "pairs": len(pairs),
        "success": success,
        "common": len(common),
        "failures": failed,
        "false_done": false_done,
    }
    for metric in ("stable_correct_ms", "controller_ms", "elapsed_ms"):
        if not common or metric not in common[0]["dp"]:
            continue
        if any(not p[e][metric] for p in common for e in success):
            raise ValueError(f"Incomplete timing for {metric}")
        result[metric] = {
            engine: median(int(p[engine][metric]) for p in common) for engine in success
        }
        result[metric]["dp_first"] = sum(
            int(p["dp"][metric]) < int(p["ff"][metric]) for p in common
        )
    if "controller_ms" in result:
        costs = [
            pair["dp"]["check_ms"] for pair in pairs.values() if pair["dp"]["check_ms"]
        ]
        result["median_recorded_check_ms"] = median(costs) if costs else None
    return result


if __name__ == "__main__":
    print(json.dumps(report(load([Path(arg) for arg in sys.argv[1:]])), indent=2))
