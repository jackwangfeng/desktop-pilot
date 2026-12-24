"""Recompute each matched pair using AppKit callbacks, not self-reported completion."""

import csv
import json
import statistics
import sys
from pathlib import Path

from score_mac_blind import score


def main(background, drive=None):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "mode",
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
            "front_kept",
        ]
    )
    cases = json.loads((background / "cases.json").read_text())
    modes = [(background, "background")]
    if drive is not None:
        modes.append((drive, "drive"))
    for folder, mode in modes:
        if json.loads((folder / "cases.json").read_text()) != cases:
            raise ValueError("mismatched manifests")
        pairs = {(i, e) for i in range(len(cases["cases"])) for e in ("dp", "ff")}
        rows = {}
        front = {
            (r["case"], r["engine"]): r["front_kept"]
            for r in map(json.loads, (folder / "progress").read_text().splitlines())
        }
        for row in score(folder, {"dp": cases, "ff": cases}, pairs):
            key = (row[0], row[2])
            kept = front[key]
            if mode == "background" and kept is not True:
                raise ValueError("unexpected foreground")
            writer.writerow([mode, *row, kept])
            rows[key] = row
        common = [
            i
            for i in range(len(cases["cases"]))
            if rows[i, "dp"][3] and rows[i, "ff"][3]
        ]
        for e in ("dp", "ff"):
            valid = sum(row[3] for row in rows.values() if row[2] == e)
            print(
                mode,
                e,
                valid,
                "paired",
                len(common),
                "app_ms",
                statistics.median(rows[i, e][6] for i in common) if common else None,
                "including_setup_ms",
                statistics.median(rows[i, e][5] + rows[i, e][6] for i in common)
                if e == "dp" and common
                else None,
                file=sys.stderr,
            )


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
