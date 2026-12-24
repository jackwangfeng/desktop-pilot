"""Audit app events, observed layout, streaming request count and skills."""

import csv
import json
import sys
from pathlib import Path
from statistics import median

from mac_routines import check_events, validate_positions
from score_mac_pair import KINDS


def score(folder, full):
    seen = set()
    for line in (folder / "progress").read_text().splitlines():
        row = json.loads(line)
        kind, i = row["kind"], row["trial"]
        if (kind, i) in seen or row["mode"] != "resident":
            raise ValueError("unexpected task")
        seen.add((kind, i))
        report = json.loads((folder / kind / str(i)).read_text())
        stamp = folder / kind / f"{i}resident.events"
        validate_positions(stamp, i)
        verified, _ = check_events(stamp, kind, 0)
        if verified != row["verified"] or report.get("requests") != row["model_turns"]:
            raise ValueError("inconsistent task evidence")
        if row["passed"]:
            skill = json.loads((folder / kind / "skill.json").read_text())
            calls = [a["action"] for a in report["steps"] if a["acknowledged"]]
            if not (
                verified
                and report["ok"]
                and report["requests"] == int(not i)
                and calls == [s["op"] for s in skill["steps"]]
                and row["app_ms"] >= 0
                and row["setup_ms"] >= 0
            ):
                raise ValueError("inconsistent action evidence")
            if not i and (
                report["skill"] != skill
                or report["streamed_fields"] != calls.count("set_text")
            ):
                raise ValueError("invalid learning report")
        row["including_setup_ms"] = (
            round(row["setup_ms"] + row["app_ms"], 1) if row["passed"] else None
        )
        yield row
    if seen != {(k, i) for k in KINDS for i in range(5 if full else 1)}:
        raise ValueError("missing trials")


def main(folders):
    rows = [
        {"batch": b, **r}
        for b, p in enumerate(folders, 1)
        for r in score(Path(p), b == 1)
    ]
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    for kind in KINDS:
        for phase in ("learn", "replay"):
            trials = [
                r
                for r in rows
                if r["kind"] == kind and (phase == "learn") == (r["trial"] == 0)
            ]
            passed = [r for r in trials if r["passed"]]
            print(
                kind,
                phase,
                len(passed),
                "/",
                len(trials),
                *[
                    median(r[key] for r in passed) if passed else "-"
                    for key in ("app_ms", "including_setup_ms")
                ],
                file=sys.stderr,
            )
    if not all(r["passed"] for r in rows):
        raise SystemExit(1)


if __name__ == "__main__":
    main(sys.argv[1:])
