"""Usage: python score.py results    # paired synthetic patch trials"""
import csv
import math
import statistics
import sys
from pathlib import Path


def trial(folder, n):
    moves = {}
    matched = {}
    for line in (folder / f'move{n}').read_text().splitlines():
        code, sent = map(int, line.split())
        moves[code] = sent
    if set(moves) != set(range(1, 251)):
        raise ValueError('missing marker timestamps')
    for line in (folder / f'read{n}').read_text().splitlines():
        fields = line.split()
        if len(fields) != 11:
            raise ValueError(f'invalid trace in read{n}')
        code, acquired, frequency, received = map(int, fields[7:])
        if code in moves and code not in matched and moves[code] <= acquired <= received:
            matched[code] = ((received - moves[code]) * 1000 / frequency,
                             received * 1000 / frequency)
    times = [v[1] for v in matched.values()]
    return [v[0] for v in matched.values()], [b-a for a, b in zip(times, times[1:])]


def stats(data):
    return [round(statistics.median(data), 3),
            round(sorted(data)[math.ceil(len(data)*.95)-1], 3)]


def main(folder):
    writer = csv.writer(sys.stdout)
    writer.writerow(['path', 'trial', 'matched', 'draws', 'median_ms', 'p95_ms',
                     'gap_median_ms', 'gap_p95_ms'])
    for label, ids in [('DXGI', (8, 11)), ('IddCx', (9, 10))]:
        delays = []
        gaps = []
        for n in ids:
            delay, gap = trial(folder, n)
            writer.writerow([label, n, len(delay), 250, *stats(delay), *stats(gap)])
            delays.extend(delay)
            gaps.extend(gap)
        writer.writerow([label, 'pooled', len(delays), 500, *stats(delays), *stats(gaps)])


if __name__ == '__main__':
    main(Path(sys.argv[1]))
