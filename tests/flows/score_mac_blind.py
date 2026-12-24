"""Recheck recorded AppKit callbacks without using either agent's success flag."""

import csv
import json
import sys
from pathlib import Path

from mac_routines import validate_positions


def score(folder, manifests, expected, lines=None):
    seen = set()
    if lines is None:
        lines = (folder / "progress").read_text().splitlines()
    for line in lines:
        row = json.loads(line)
        i, engine = row["case"], row["engine"]
        key = (i, engine)
        if key in seen or key not in expected:
            raise ValueError(key)
        seen.add(key)
        case = manifests[engine]["cases"][i]
        log = folder / f"{i}-{engine}"
        stamp = log.with_suffix(".events")
        validate_positions(stamp, 2 if case["shift"] else 1)
        events = (
            [s.split(" ", 2) for s in stamp.read_text().splitlines()]
            if stamp.exists()
            else []
        )
        fields = "|".join(case["values"].get(k, "") for k in case["fields"])
        ok = [(e[1], e[2]) for e in events] == [(a, fields) for a in case["actions"]]
        if (
            ok != row["ok"]
            or case["tier"] != row["tier"]
            or ok != (row["app_ms"] is not None)
        ):
            raise ValueError(log)
        report = {} if engine == "ff" else json.loads(log.read_text())
        yield [
            i,
            case["tier"],
            engine,
            int(ok),
            row["reported"],
            row["setup_ms"],
            row["app_ms"],
            report.get("requests"),
            row["error"],
            "|".join(e[1] for e in events),
        ]
    if seen != expected:
        raise ValueError(expected - seen)


def main(one, two=None):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "batch",
            "case",
            "tier",
            "engine",
            "verified",
            "reported",
            "setup_ms",
            "app_ms",
            "requests",
            "error",
            "actions",
        ]
    )
    if two is None:
        lines = (one / "progress").read_text().splitlines()
        for number, name in enumerate(("first", "cases"), 1):
            folder = one / name
            manifest = json.loads((folder / "cases.json").read_text())
            count = len(manifest["cases"])
            expected = {(i, "dp") for i in range(count)}
            for row in score(folder, {"dp": manifest}, expected, lines[:count]):
                writer.writerow([number, *row])
            lines = lines[count:]
        if lines:
            raise ValueError("extra regression records")
        return
    first, second = [json.loads((f / "cases.json").read_text()) for f in (one, two)]
    for number, folder, manifest in [(1, one, first), (2, two, second)]:
        pairs = {(i, e) for i in range(len(manifest["cases"])) for e in ("dp", "ff")}
        for row in score(folder, {"dp": manifest, "ff": manifest}, pairs):
            writer.writerow([number, *row])
    extra = two / "extra"
    replay = json.loads((extra / "cases.json").read_text())
    expected = {(5, "dp")} | {
        (i, "replay")
        for i in range(len(second["cases"]))
        if json.loads((two / f"{i}-dp").read_text()).get("skill")
    }
    for row in score(extra, {"dp": first, "replay": replay}, expected):
        writer.writerow(["retest" if row[2] == "dp" else "replay", *row])


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
