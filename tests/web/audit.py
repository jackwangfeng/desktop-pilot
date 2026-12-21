"""Aggregate fixed-pair field runs without dropping failures or mixing versions."""

import csv
import itertools
import json
import statistics
import sys
from pathlib import Path

from field import FIELD
from score_sites import compare


def audit(roots):
    frozen = roots[0].joinpath("frozen.sha256").read_bytes()
    out = []
    for index, root in enumerate(roots, 1):
        if (root / "frozen.sha256").read_bytes() != frozen:
            raise ValueError("build changed between rounds")
        for task, (url, goal, _) in FIELD.items():
            rows = list(compare(root, task))
            pair = {
                "round": index,
                "task": task,
                "url": url,
                "goal": goal,
                "changed_pixels_pct": rows[0][7],
                "same_controls": rows[0][8],
            }
            starts = {}
            for row in rows:
                engine = row[1]
                (file,) = root.glob(f"{task}-{engine}.*/result.json")
                result = json.loads(file.read_text())
                if (result["url"], result["goal"]) != (url, goal):
                    raise ValueError(file)
                times = result["samples"]
                if times and (
                    times[0][1]
                    or any(
                        a[0] > b[0] or a[1] == b[1]
                        for a, b in itertools.pairwise(times)
                    )
                ):
                    raise ValueError(file)
                if row[2] and (
                    not times or not times[-1][1] or result.get("final_path") != url
                ):
                    raise ValueError(file)
                starts[engine] = result.get("started_ns")
                pair.update(
                    {
                        engine + "_ok": row[2],
                        engine + "_ms": row[3],
                        engine + "_controller_ms": row[4],
                        engine + "_status": row[5],
                        engine + "_exception": row[6],
                    }
                )
            pair["first"] = min(starts, key=starts.get) if all(starts.values()) else ""
            out.append(pair)
    return out


def report(rows):
    both = [r for r in rows if r["dp_ok"] and r["ff_ok"]]
    print(f"{len(rows)} pairs, {len(both)} shared passes")
    for engine, other in (("dp", "ff"), ("ff", "dp")):
        timings = [r[engine + "_ms"] for r in both]
        print(
            engine,
            "passes",
            sum(r[engine + "_ok"] for r in rows),
            "clean",
            sum(
                r[engine + "_ok"]
                and r[engine + "_status"] == "done"
                and not r[engine + "_exception"]
                for r in rows
            ),
            "earlier",
            sum(r[engine + "_ms"] < r[other + "_ms"] for r in both),
            "median",
            statistics.median(timings) if timings else None,
        )


if __name__ == "__main__":
    rows = audit([Path(x) for x in sys.argv[2:]])
    with Path(sys.argv[1]).open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    report(rows)
    report([r for r in rows if r["same_controls"] and r["changed_pixels_pct"] == 0])
