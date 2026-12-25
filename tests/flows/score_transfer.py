"""Score the two-digit cross-app holdout, including repeated Delete and disk state."""
from pathlib import Path
import json
from statistics import median
import sys


def score(root, tag):
    rows = [json.loads(line) for line in (root / (tag + ".out")).read_text().splitlines()]
    order = [(i, engine, task) for i in range(8)
             for engine in (["ff", "dp"] if i % 2 else ["dp", "ff"]) for task in ["calc", "text"]]
    if [(r["i"], r["engine"], r["task"]) for r in rows] != order:
        raise ValueError("missing, extra or reordered steps")
    for row in rows:
        i, engine = row["i"], row["engine"]
        a, b = str(i + 1), str(1 + (i * 5 + 3) % 9)
        calc = row["task"] == "calc"
        actions = row["attempts"]
        expected = [a, b, "删除", "删除"] if calc else ["First Text View"]
        if not row["passed"] or [step["action"] for step in actions] != expected:
            raise ValueError("action plan or receipt failure")
        for step in actions:
            if not (step["verified"] and step["posted"] and 0 < step["active_ms"] <= step["total_ms"]):
                raise ValueError("missing receipt or invalid timing")
            if engine == "dp" and step["via"] != ("ax_press" if calc else "text"):
                raise ValueError("unexpected path")
        for key in ["total_ms", "active_ms"]:
            if round(sum(step[key] for step in actions), 2) != row[key]:
                raise ValueError("timing mismatch")
        if calc:
            if row["digit"] != a + b:
                raise ValueError("calculator readback")
        else:
            path = root / f"DPBench103-{tag}-{i}-{engine}.txt"
            if not row["persisted"] or path.read_bytes() != ("Bench校验" + a + b).encode():
                raise ValueError("saved content mismatch")
    result = {}
    for task in ["calc", "text", "both"]:
        for key in ["total_ms", "wall_ms", "active_ms"]:
            x, y = [[sum(r[key] for r in rows if r["engine"] == e and r["i"] == i
                          and task in ("both", r["task"])) for i in range(8)] for e in ["dp", "ff"]]
            result[task + "_" + key] = dict(dp=round(median(x), 2), ff=round(median(y), 2),
                wins=sum(a < b for a, b in zip(x, y)), losses=sum(a > b for a, b in zip(x, y)))
    return result


if __name__ == "__main__":
    print(json.dumps(score(Path(sys.argv[1]), sys.argv[2]), indent=2))
