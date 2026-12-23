"""Compare paired native drag traces for ONE predeclared configuration."""
import csv
import json
import random
import sys
from math import isfinite
from pathlib import Path
from statistics import median

from analyze import metrics, trials


def paired(a, b):
    # Pairing matters: load and network conditions can drift over the run.
    diff = [x - y for x, y in zip(a, b, strict=True)]
    rng = random.Random(23)
    bootstrap = [median(rng.choices(diff, k=len(diff))) for _ in range(10000)]
    # Keep full precision for the gate, round only the reported numbers.
    bootstrap.sort()
    low, high = bootstrap[249], bootstrap[9749]
    return dict(pilot=median(a), rustdesk=median(b), delta_ms=median(diff),
                ci95_ms=[round(low, 3), round(high, 3)],
                passed=bool(median(b) > 0 and median(a) <= .9 * median(b) and high < 0))


def compare(records):
    if not records or len(records) % 4:
        raise ValueError("expected complete ABBA blocks, including failed trials")
    pairs = []
    failures = [0, 0]
    for i in range(0, len(records), 2):
        pair = records[i:i+2]
        if i % 4:
            pair = pair[::-1]
        if [p[0] for p in pair] != ["pilot", "rustdesk"]:
            raise ValueError("incorrect ABBA order")
        for side, (_, row) in enumerate(pair):
            failures[side] += row is None
        if all(row is not None for _, row in pair):
            pairs.append([row for _, row in pair])
    result = dict(attempted_pairs=len(records)//2, valid_pairs=len(pairs),
                  failed_pilot=failures[0], failed_rustdesk=failures[1],
                  drag_gate="insufficient")
    if len(pairs) < 10:
        return result
    a, b = zip(*pairs)
    for key in ("lag95_ms", "gap95_ms"):
        result[key] = paired([p[key] for p in a], [p[key] for p in b])
    stalls = [sum(p["stalls100"] for p in group) for group in (a, b)]
    result["stalls100_pilot_rustdesk"] = stalls
    passed = (failures[0] <= failures[1] and stalls[0] <= stalls[1]
              and result["lag95_ms"]["passed"] and result["gap95_ms"]["passed"])
    result["drag_gate"] = "pass" if passed else "fail"
    return result


def read(path):
    seen = set()
    cache = {}
    with path.open(encoding="utf-8-sig", newline="") as f:
        for row in csv.DictReader(f):
            label = row["product"]
            if row["failure"].strip():
                yield label, None
                continue
            file = (path.parent / row["trace"]).resolve()
            index = int(row["trial"])
            if (file, index) in seen:
                raise ValueError(f"reused trace {file.name} {index}")
            seen.add((file, index))
            if file not in cache:
                entries = list(trials(file))
                cache[file] = {e["index"]: e for e in entries}
                if len(entries) != len(cache[file]):
                    raise ValueError(f"ambiguous trial ids in {file.name}")
            try:
                data = metrics(**cache[file][index])
                if not all(isfinite(v) for v in data.values()):
                    raise ValueError("invalid measurement")
            except (ValueError, KeyError, StopIteration, IndexError) as error:
                print(file.name, index, "invalid", error, file=sys.stderr)
                data = None
            yield label, data


if __name__ == "__main__":
    print(json.dumps(compare(list(read(Path(sys.argv[1])))), indent=2))
