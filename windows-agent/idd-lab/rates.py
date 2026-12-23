"""Score paired m<case> and r<case> QPC logs from one Windows session."""
import argparse
import csv
import math
from pathlib import Path
import re
import sys


def gaps(values):
    return [b - a for a, b in zip(values, values[1:])]


def score(name, moves, captures):
    draw = {}
    for line in moves:
        code, qpc = map(int, line.split())
        if code != len(draw) + 1 or qpc <= draw.get(code - 1, 0):
            raise ValueError("invalid draw sequence")
        draw[code] = qpc
    if len(draw) != 250:
        raise ValueError("incomplete marker run")
    codec = name.startswith("c")
    freq = None
    verified = frames = duplicates = rejected = 0
    seen = {}
    for line in captures:
        fields = line.split()
        if codec and line.startswith("verified "):
            verified = int(fields[1])
            continue
        if len(fields) != 11 + codec or fields[6] not in ("dxgi", "full", "patch"):
            raise ValueError(f"invalid reader record: {line.strip()}")
        frames += 1
        code, acquired, hz, ready = map(int, fields[7:11])
        end = int(fields[-1])
        if hz <= 0 or freq not in (None, hz) or not acquired <= ready <= end:
            raise ValueError("inconsistent clock")
        freq = hz
        if not code:
            continue
        if code not in draw or acquired < draw[code]:
            rejected += 1
        elif code in seen:
            duplicates += 1
        elif seen and (code <= max(seen) or end <= seen[max(seen)][-1]):
            raise ValueError("out-of-order sample")
        else:
            seen[code] = (acquired, ready, end)
    if codec and verified != frames:
        raise ValueError("codec verification incomplete")
    if len(seen) < 2:
        raise ValueError("no usable marker interval")
    times = [t[-1] for t in seen.values()]
    result = dict(case=name, drawn=len(draw), matched=len(seen),
                  missed_pct=round(100 * (1 - len(seen) / len(draw)), 2),
                  duplicate=duplicates, rejected=rejected, verified=verified,
                  source_fps=round((len(draw)-1)*freq/(draw[len(draw)]-draw[1]), 2),
                  observed_fps=round((len(times)-1)*freq/(times[-1]-times[0]), 2))

    def stats(label, samples):
        values = sorted(samples)
        for p in (50, 95, 99):
            ticks = values[math.ceil(p * len(values) / 100) - 1]
            result[f"{label}_p{p}_ms"] = round(ticks * 1000 / freq, 3)

    stats("source_gap", gaps(list(draw.values())))
    stats("gap", gaps(times))
    stats("latency", (end - draw[k] for k, (_, _, end) in seen.items()))
    stats("to_acquire", (a - draw[k] for k, (a, _, _) in seen.items()))
    stats("read", (r - a for a, r, _ in seen.values()))
    stats("codec_check", (e - r for _, r, e in seen.values()))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory
    writer = None
    for path in sorted(directory.glob("m*"), key=lambda p: (len(p.name), p.name)):
        name = path.name[1:]
        if not re.fullmatch(r"[dic][sL](60|90|120)", name):
            continue
        with path.open() as moves, (directory / ("r" + name)).open() as reads:
            row = score(name, moves, reads)
        if writer is None:
            writer = csv.DictWriter(sys.stdout, fieldnames=row.keys(), lineterminator="\n")
            writer.writeheader()
        writer.writerow(row)
    if writer is None:
        parser.error("no paired logs")
