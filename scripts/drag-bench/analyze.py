"""Analyze one Windows QPC trace per argument. Distances are viewer pixels."""
import csv
from bisect import bisect_right
from math import ceil
from pathlib import Path
import sys


def trials(path):
    trial = None
    for line in path.read_text().splitlines():
        key, *v = line.split()
        if key == "marker":
            if trial:
                yield trial
            trial = dict(index=int(v[0]), origin=int(v[1]), seen=[], inputs=[])
        elif key == "input":
            trial["inputs"].append((float(v[0]), int(v[1])))
        elif key == "up":
            trial["up"] = float(v[0])
        elif key == "seen":
            trial["seen"].append((float(v[0]), int(v[1])))
    if trial:
        yield trial


def percentile(a, p):
    return round(sorted(a)[ceil(p * len(a)) - 1], 1)


def metrics(index, origin, seen, inputs, up=None):
    if len(inputs) != 201 or up is None:
        raise ValueError("interrupted")
    start = inputs[0][1]
    pointer = [(t, x - start) for t, x in inputs]
    samples = [(t, x - origin) for t, x in seen if x >= 0]
    if not samples or len(samples) < len(seen) * .98:
        raise ValueError("marker lost")
    peak = max(x for _, x in samples)
    if not 450 <= peak <= 525 or abs(samples[-1][1]) > 5:
        raise ValueError("incomplete motion")
    top = next(i for i, (_, x) in enumerate(samples) if x == peak)
    onset = next(t for t, x in samples if x >= 4)
    reverse = next(t for t, x in samples[top:] if x <= peak - 4)
    settled = samples[1 + max(i for i, (_, x) in enumerate(samples) if abs(x) > 5)][0]
    lag = []
    for level in range(50, 451, 25):
        for events, frames, sign in [(pointer[:101], samples[:top+1], 1),
                                     (pointer[100:], samples[top:], -1)]:
            def crossing(series):
                return next(t for t, x in series if sign * (x - level) >= 0)
            lag.append(crossing(frames) - crossing(events))
    changes = []
    errors = []
    last = 0
    times = [t for t, _ in pointer]
    for t, x in samples:
        if abs(x - last) >= 3:
            changes.append(t)
            last = x
        if times[1] <= t <= up:
            errors.append(abs(pointer[bisect_right(times, t)-1][1] - x))
    gaps = [b - a for a, b in zip(changes, changes[1:])]
    if not gaps or not errors:
        raise ValueError("insufficient samples")
    return dict(trial=index, onset_ms=round(onset-times[1], 1),
                lag50_ms=percentile(lag, .5), lag95_ms=percentile(lag, .95),
                reverse_ms=round(reverse-times[101], 1),
                settle_ms=round(max(0, settled-up), 1), peak_shortfall_px=500-peak,
                error50_px=percentile(errors, .5), error95_px=percentile(errors, .95),
                gap50_ms=percentile(gaps, .5), gap95_ms=percentile(gaps, .95),
                gap99_ms=percentile(gaps, .99), stalls100=sum(g >= 100 for g in gaps),
                moves_per_s=round(1000*len(gaps)/sum(gaps), 1),
                sample95_ms=percentile([b[0]-a[0] for a,b in zip(seen,seen[1:])], .95))


if __name__ == "__main__":
    writer = None
    for name in sys.argv[1:]:
        for trial in trials(Path(name)):
            try:
                row = dict(trace=Path(name).stem, **metrics(**trial))
            except (ValueError, StopIteration) as exc:
                print(name, trial["index"], "invalid", exc, file=sys.stderr)
                continue
            if writer is None:
                writer = csv.DictWriter(sys.stdout, fieldnames=row.keys())
                writer.writeheader()
            writer.writerow(row)
    if writer is None:
        sys.exit("No complete trials")
