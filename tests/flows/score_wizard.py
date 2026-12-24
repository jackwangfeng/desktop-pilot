"""Score a Wizard event file: python3 score_wizard.py EVENTS [--value Hazel] [--start SECONDS]

Prints one JSON object. Exit 0 = passed, 1 = failed, 2 = bad arguments.
Event lines are "<uptime> <title> <field values>", as written by Fixture.swift.
"""

import argparse
import json
import math
import sys
from pathlib import Path

STEPS = ["Search", "Details", "Preview", "Finish"]


def score(text, value="Hazel", start=None):
    events, malformed = [], []
    for number, line in enumerate(text.split("\n"), 1):
        if not line:
            continue
        parts = line.split(" ", 2)
        try:
            when = float(parts[0])
            if len(parts) != 3 or not math.isfinite(when):
                raise ValueError
        except ValueError:
            malformed.append(number)
            continue
        events.append((when, parts[1], parts[2]))
    names = [e[1] for e in events]
    presses = [n for n in names if n != "Trap"]
    known = [n for n in presses if n in STEPS]
    first_seen = list(dict.fromkeys(known))
    times = [e[0] for e in events]
    result = {
        "sequence": names,
        "misclicks": names.count("Trap"),
        "duplicates": {n: known.count(n) for n in STEPS if known.count(n) > 1},
        "missing": [n for n in STEPS if n not in known],
        "unexpected": [n for n in presses if n not in STEPS],
        "out_of_order": first_seen != [n for n in STEPS if n in known],
        # Indexes into sequence, Trap presses included.
        "field_errors": [i for i, e in enumerate(events) if e[2] != value],
        "time_errors": [
            i
            for i, t in enumerate(times)
            if (i and t < times[i - 1]) or (start is not None and t < start)
        ],
        "malformed_lines": malformed,
    }
    # completed: every step once and in order, even if a Trap was hit on the way.
    result["completed"] = presses == STEPS
    result["passed"] = names == STEPS and not (
        result["field_errors"] or result["time_errors"] or malformed
    )
    result["app_ms"] = (
        round((times[-1] - start) * 1000, 1)
        if result["passed"] and start is not None
        else None
    )
    return result


def score_file(path, value="Hazel", start=None):
    path = Path(path)
    # The fixture creates the file on the first press, so absent = no presses.
    exists = path.exists()
    text = path.read_text(encoding="utf-8") if exists else ""
    return {"file_exists": exists, **score(text, value, start)}


def main(argv=None):
    parser = argparse.ArgumentParser(description="Score a Wizard event file.")
    parser.add_argument("events")
    parser.add_argument("--value", default="Hazel")
    parser.add_argument("--start", type=float, help="same clock as the events")
    args = parser.parse_args(argv)
    result = score_file(args.events, args.value, args.start)
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
