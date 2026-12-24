"""Summarize matched macOS runs. Keep initialization and dispatch separate."""
import csv
import random
import sys
from pathlib import Path
from statistics import median

DEFAULT = Path(__file__).resolve().parents[1] / "docs/freefall-form-lab.csv"


def compare(rows, batch, left, right, metric):
    runs = {left: {}, right: {}}
    for row in rows:
        if row["batch"] != batch or row["mode"] not in runs:
            continue
        query = row["query"]
        group = runs[row["mode"]]
        if query in group:
            raise ValueError(f"duplicate {batch} / {row['mode']} / {query}")
        group[query] = row
    a, b = runs[left], runs[right]
    if not a or a.keys() != b.keys():
        raise ValueError(f"unpaired {batch} / {left} / {right}")
    pairs = [(float(a[q][metric]), float(b[q][metric])) for q in a
             if a[q]["verified"] == b[q]["verified"] == "1"]
    print(f"{batch} {metric}  {len(pairs)}/{len(a)} pairs verified")
    if not pairs:
        return
    x, y = zip(*pairs)
    diffs = [i - j for i, j in pairs]
    rng = random.Random(923)
    sampled = sorted(median(rng.choices(diffs, k=len(diffs))) for _ in range(10000))
    print(f"  {left} {median(x):.3f} ms, {right} {median(y):.3f} ms"
          f"  paired median difference {median(diffs):.3f} ms"
          f"  bootstrap 95% [{sampled[249]:.3f}, {sampled[9749]:.3f}]")


if __name__ == "__main__":
    source = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT
    with source.open(newline="", encoding="utf-8") as handle:
        data = list(csv.DictReader(handle))
    for field in ("plan_ms", "app_ms", "done_ms"):
        compare(data, "blind", "form", "ff", field)
    for name in ("blind", "duel", "confirm", "final", "split"):
        if any(r["batch"] == name for r in data):
            compare(data, name, "fixed", "direct", "dispatch_pair_ms")

    if any(r["batch"] == "split" for r in data):
        compare(data, "split", "fixed", "direct", "native_ms")
    retained = [dict(row, batch="retained") for row in data
                if row["batch"] in ("blind", "confirm", "split")]
    compare(retained, "retained", "fixed", "direct", "dispatch_pair_ms")
    for mode in ("fixed", "direct"):
        times = sorted(float(row["dispatch_pair_ms"]) for row in retained
                       if row["mode"] == mode and row["verified"] == "1")
        if times:
            print(f"{mode} nearest rank P95 {times[(95 * len(times) - 1) // 100]:.3f} ms")
