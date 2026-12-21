"""Summarize paired Freefall Brain runs without pooling different clocks.

Run with the same environment as tests/web/audit.py. Use one --public
argument per independent run, plus an optional --mini directory.
"""
import argparse
import csv
import json
from pathlib import Path
from statistics import median

from score_sites import compare


def read(root, name):
    (path,) = root.glob(name + '.*/result.json')
    return json.loads(path.read_text())


def actions(run):
    return [s for s in run['steps'] if s.get('response', '').split()[:1]
            and s['response'].split()[0] not in ('done', 'note', 'say', 'task', 'inspect', 'wait')
            and not s.get('skipped')]


def pairs(root, mini=False):
    with (root / 'results.csv').open(newline='') as f:
        rows = list(csv.DictReader(f))
    seen = set()
    for a, b in zip(rows[::2], rows[1::2], strict=True):
        task, seed = a['task'], a.get('seed', '')
        key = (task, seed)
        if key in seen or (b['task'], b.get('seed', '')) != key:
            raise ValueError('duplicate or unmatched pair')
        seen.add(key)
        if [a['engine'], b['engine']] != ['dp', 'ff'] or a['goal'] != b['goal']:
            raise ValueError('goal or engine mismatch')
        if not mini:
            checked = list(compare(root, task))
            for row, check in zip((a, b), checked):
                if [str(x) for x in check] != list(row.values()):
                    raise ValueError('evidence differs from score CSV')
        out = dict(suite='mini' if mini else 'web', run=root.name, task=task, seed=seed,
                   goal=a['goal'], url=a.get('url', ''), pixel_diff_pct=a.get('different_pixels_pct', ''),
                   same_controls=a.get('same_controls', ''))
        starts = {}
        for row in (a, b):
            e = row['engine']
            r = read(root, '-'.join(filter(None, (task, seed, e))))
            ok = bool(int(row['verified']))
            if (r['engine'], r['task'], r.get('goal', ''), r['verified']) != (e, task, a['goal'], ok):
                raise ValueError('inconsistent raw evidence')
            if mini:
                if r['seed'] != int(seed) or ok != bool(r.get('done') and r.get('raw') == 1):
                    raise ValueError('invalid episode score')
            elif ok and not (r['state_ok'] and r['samples'][-1][1] and r['final_path'] == row['url']):
                raise ValueError('incorrect final state')
            starts[e] = r.get('started_ns')
            steps = actions(r)
            out.update({e + '_' + k: v for k, v in dict(
                ok=int(ok), status=r.get('status', 'error'), exception=int('error' in r),
                started=int(bool(starts[e])), state_ms=r['samples'][-1][0] if ok and not mini else '',
                controller_ms=r.get('elapsed_ms', ''), first_ms=steps[0]['at'] if steps else '',
                actions=len(steps), turns=r.get('turns', ''),
                step_total_ms=sum(s['ms'] for s in steps) if steps and all('ms' in s for s in steps) else '',
                step_errors=' | '.join(str(s['error']) for s in steps if s.get('error'))
            ).items()})
        out['first'] = min(starts, key=starts.get) if all(starts.values()) else ''
        yield out


def summary(rows):
    both = [r for r in rows if r['dp_ok'] and r['ff_ok']]
    data = dict(pairs=len(rows), shared=len(both))
    for e in ('dp', 'ff'):
        data[e + '_passes'] = sum(r[e + '_ok'] for r in rows)
        data[e + '_started'] = sum(r[e + '_started'] for r in rows)
        data[e + '_clean_passes'] = sum(r[e + '_ok'] and r[e + '_status'] == 'done'
                                          and not r[e + '_exception'] for r in rows)
        data[e + '_false_done'] = sum(r[e + '_status'] == 'done' and not r[e + '_ok'] for r in rows)
    for key in ('state_ms', 'controller_ms', 'first_ms', 'step_total_ms', 'actions', 'turns'):
        x, y = 'dp_' + key, 'ff_' + key
        paired = [r for r in both if r[x] != '' and r[y] != '']
        if not paired:
            continue
        d = dict(n=len(paired), dp=median(r[x] for r in paired), ff=median(r[y] for r in paired),
                 dp_lower=sum(r[x] < r[y] for r in paired), ties=sum(r[x] == r[y] for r in paired))
        if all(r[y] > 0 for r in paired):
            d['median_paired_reduction_pct'] = round(100 * median(1 - r[x]/r[y] for r in paired), 1)
        data[key] = d
    return data


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('output', type=Path)
    p.add_argument('--public', type=Path, action='append', required=True)
    p.add_argument('--mini', type=Path)
    args = p.parse_args()
    if len({path.resolve() for path in args.public}) != len(args.public):
        p.error('duplicate run')
    if len({(path/'frozen.sha256').read_bytes() for path in args.public}) != 1:
        p.error('different public builds')
    web = [r for root in args.public for r in pairs(root)]
    mini = list(pairs(args.mini, True)) if args.mini else []
    data = dict(web=summary(web), same=summary([r for r in web if r['same_controls']=='1'
                                             and r['pixel_diff_pct'] and float(r['pixel_diff_pct']) == 0]),
                both_started=summary([r for r in web if r['dp_started'] and r['ff_started']]),
                mini=summary(mini))
    args.output.mkdir(parents=True, exist_ok=True)
    with (args.output / 'pairs.csv').open('w', newline='', encoding='utf-8-sig') as f:
        writer = csv.DictWriter(f, fieldnames=web[0])
        writer.writeheader()
        writer.writerows(web + mini)
    (args.output / 'summary.json').write_text(json.dumps(data, indent=2)+'\n')
    print(json.dumps(data['web']))
