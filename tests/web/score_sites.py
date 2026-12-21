"""Report every planned pair, including pre-action failures and page drift."""

import csv
import json
import sys
from pathlib import Path

from field import FIELD
from PIL import Image, ImageChops

TASKS = ("calc", "length", "wiki", "date", "temp", "map", "python", "theme")


def compare(root, task):
    entries = []
    for engine in ("dp", "ff"):
        files = list(root.glob(f"{task}-{engine}.*/result.json"))
        if len(files) != 1:
            raise ValueError(f"{task} {engine} expected one result, got {len(files)}")
        path = files[0]
        item = json.loads(path.read_text())
        if (item["task"], item["engine"]) != (task, engine):
            raise ValueError(path)
        entries.append((path.parent, item))
    (a, left), (b, right) = entries
    if any(left[k] != right[k] for k in ["goal", "url"]):
        raise ValueError(f"unmatched goals on {task}")
    drift = ""
    if all((path / "00.png").exists() for path, _ in entries):
        with Image.open(a / "00.png") as x, Image.open(b / "00.png") as y:
            if x.size != y.size or x.size != (1024, 768):
                raise ValueError("geometry mismatch")
            delta = ImageChops.difference(x.convert("RGB"), y.convert("RGB"))
            bands = delta.split()
            peak = ImageChops.lighter(bands[0], ImageChops.lighter(*bands[1:]))
            drift = round(100 * (1 - peak.histogram()[0] / (x.width * x.height)), 5)
    controls = bool(
        left["tables"] and right["tables"] and left["tables"][0] == right["tables"][0]
    )
    for folder, r in entries:
        ok = r["verified"] is True
        if ok and not (folder / "final.png").exists():
            raise ValueError("missing evidence")
        timing = r["samples"][-1][0] if ok else ""
        yield [
            task,
            r["engine"],
            int(ok),
            timing,
            r.get("elapsed_ms", ""),
            r.get("status", "error"),
            int("error" in r),
            drift,
            int(controls),
            r["goal"],
            r["url"],
        ]


if __name__ == "__main__":
    root = Path(sys.argv[1])
    selected = (
        ("soup", "miles", "wolf", "geo") if "--holdout" in sys.argv[2:] else TASKS
    )
    if "--field" in sys.argv:
        selected = tuple(FIELD)
    rows = [row for task in selected for row in compare(root, task)]
    writer = csv.writer(sys.stdout)
    writer.writerow(
        [
            "task",
            "engine",
            "verified",
            "stable_correct_ms",
            "controller_ms",
            "status",
            "exception",
            "different_pixels_pct",
            "same_controls",
            "goal",
            "url",
        ]
    )
    writer.writerows(rows)
