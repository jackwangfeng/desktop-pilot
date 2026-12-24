"""Audit the automatic skill test against independent application callbacks."""

import csv
import json
import sys
from pathlib import Path

from score_mac_blind import score


def main(root):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "phase",
            "case",
            "tier",
            "prepared",
            "requests",
            "setup_ms",
            "app_ms",
            "total_to_callback_ms",
        ]
    )
    progress = (root / "progress").read_text().splitlines()
    original = json.loads((root / "cases.json").read_text())
    count = len(original["cases"])
    if (
        len(progress) != 2 * count
        or len(list((root / "library").glob("*.json"))) != count
    ):
        raise ValueError("incomplete run")
    for phase in ("learn", "replay"):
        folder = root / phase
        manifest = json.loads((folder / "cases.json").read_text())
        lines, progress = progress[:count], progress[count:]
        for row in score(
            folder, {"auto": manifest}, {(i, "auto") for i in range(count)}, lines
        ):
            i, tier, _, ok, reported, setup, app, requests, *_ = row
            case = manifest["cases"][i]
            old = original["cases"][i]
            record = json.loads((folder / f"{i}-auto").read_text())
            if not (
                ok
                and reported
                and record["skill_mode"] == phase
                and record["skill_revision"] == 1
            ):
                raise ValueError((phase, i))
            if phase == "learn":
                if (
                    not record["skill_saved"]
                    or case != old
                    or requests != len(case["actions"])
                ):
                    raise ValueError(i)
            elif (
                requests != 0
                or case["values"] == old["values"]
                or case["shift"] == old["shift"]
                or case["actions"] != old["actions"]
            ):
                raise ValueError(i)
            writer.writerow(
                [phase, i, tier, i % 2, requests, setup, app, round(setup + app, 1)]
            )


if __name__ == "__main__":
    main(Path(sys.argv[1]))
