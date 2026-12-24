"""Report in matched task/variant groups, with cold and ready latency separate."""

import csv
import json
import sys
from pathlib import Path
from statistics import median

KINDS = ("Single", "Pair", "Form", "Triple", "Steps", "Wizard")


def collect(ff, dp):
    rows = {}

    def add(kind, trial, mode, variant, ok, app, setup, turns, reason):
        key = (kind, int(trial), mode)
        if (
            key in rows
            or kind not in KINDS
            or not 0 <= int(trial) <= 4
            or mode not in ("ordinary", "freefall", "warm")
        ):
            raise ValueError(key)
        if mode == "warm" and (not int(trial) or setup is None or setup < 0):
            raise ValueError(key)
        expected = (
            "learn" if not int(trial) else ("same" if int(trial) % 2 else "layout")
        )
        if variant != expected:
            raise ValueError("mismatched variants")
        app = float(app) if app not in (None, "") else None
        if ok and (app is None or app < 0 or (int(trial) and int(turns) != 0)):
            raise ValueError("unverified latency")
        rows[key] = {
            "kind": kind,
            "trial": int(trial),
            "mode": mode,
            "variant": variant,
            "passed": int(ok),
            "app_ms": app,
            "setup_ms": setup,
            "model_turns": turns,
            "outcome": reason,
        }

    with ff.open() as f:
        for r in csv.DictReader(f):
            add(
                r["kind"],
                r["trial"],
                "freefall",
                r["variant"],
                r["outcome"] in ("learned", "replayed"),
                r["app_ms"],
                None,
                r["turns"],
                r["outcome"],
            )
    for l in dp.read_text().splitlines():
        r = json.loads(l)
        if r["mode"] == "freefall" or (r["passed"] and not r["verified"]):
            raise ValueError("invalid DesktopPilot sample")
        result = (
            ("learned" if not r["trial"] else "replayed")
            if r["passed"]
            else r["error"] or "verification_failed"
        )
        add(
            r["kind"],
            r["trial"],
            r["mode"],
            r["variant"],
            r["passed"],
            r["app_ms"],
            r["setup_ms"],
            r["model_turns"],
            result,
        )
    for k in KINDS:
        for engine in ("freefall", "ordinary"):
            trained = rows[k, 0, engine]["passed"]
            for mode in [engine] if engine == "freefall" else [engine, "warm"]:
                for i in range(1, 5):
                    if bool(trained) != ((k, i, mode) in rows):
                        raise ValueError((k, i, mode, "unexpected or missing replay"))
    return rows


def report(rows):
    writer = csv.DictWriter(
        sys.stdout, fieldnames=next(iter(rows.values())).keys(), lineterminator="\n"
    )
    writer.writeheader()
    for k in KINDS:
        for mode in ["freefall", "ordinary", "warm"]:
            group = [rows[k, i, mode] for i in range(5) if (k, i, mode) in rows]
            writer.writerows(group)
            trials = [r for r in group if r["trial"]]
            passed = [r for r in trials if r["passed"]]
            numbers = [r["app_ms"] for r in passed]
            total = [r["app_ms"] + (r["setup_ms"] or 0) for r in passed]
            print(
                k,
                mode,
                len(numbers),
                "/",
                len(trials),
                median(numbers) if numbers else "-",
                median(total) if total else "-",
                file=sys.stderr,
            )


if __name__ == "__main__":
    report(collect(*map(Path, sys.argv[1:])))
