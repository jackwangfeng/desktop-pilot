"""Verify a mac_three batch from application events, retaining all failures."""
from collections import Counter
import csv
import json
import math
from pathlib import Path
from statistics import median
import sys


def score(root, csv_path=None):
    cases = json.loads((root / "cases.json").read_text())
    records = [json.loads(line) for line in root.with_suffix(".jsonl").read_text().splitlines()]
    engines = sorted(cases[0]["order"]) if cases else []
    if (not engines or len(engines)!=len(set(engines))
            or any(sorted(c["order"])!=engines for c in cases)):
        raise ValueError("inconsistent engines")
    expected = [(i,e) for i,c in enumerate(cases) for e in c["order"]]
    if [(r["i"], r["engine"]) for r in records] != expected:
        raise ValueError("incomplete, duplicate or unordered samples")
    for r in records:
        case = cases[r["i"]]
        f = root / '{}-{}.events'.format(r["i"], r["engine"])
        events = [s.split(" ", 2) for s in f.read_text().splitlines()] if f.exists() else []
        times = [float(t) for t, _, _ in events]
        valid = ([a for _,a,_ in events] == case["actions"] and
                 all(v.split("|") == case["values"] for _,_,v in events))
        if r["verified"] != valid or r["traps"] != sum(a=="Trap" for _,a,_ in events):
            raise ValueError(f"event mismatch in {f}")
        ok = valid and r["error"] is None and times == sorted(times) and times[0] >= r["start"]
        ms = round(1000*(times[-1]-r["start"]),1) if ok else None
        active = round(1000*(times[-1]-r["ready"]),1) if ok else None
        if r["active_ms"] != active or (ok and not r["start"] <= r["ready"] <= times[0]):
            raise ValueError(f"setup mismatch in {f}")
        if r["passed"] != ok or r["ms"] != ms or r["group"] != case["group"]:
            raise ValueError(f"score mismatch in {f}")
        r["setup_ms"] = round(1000*(r["ready"]-r["start"]),1) if ok else None
        r["first_ms"] = round(1000*(times[0]-r["ready"]),1) if ok else None
        r["remaining_ms"] = round(1000*(times[-1]-times[0]),1) if ok and len(times)>1 else None
        r["order"] = 1 + case["order"].index(r["engine"])
        r["shift"] = case.get("shift")
    if csv_path:
        cols = ["i","group","engine","order","shift","passed","verified","traps","ms","setup_ms",
                "active_ms","first_ms","remaining_ms","error"]
        with open(csv_path, "w", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=cols, extrasaction="ignore",lineterminator="\n")
            writer.writeheader()
            writer.writerows(records)
    out = {}
    for group in ["all"] + sorted({c["group"] for c in cases}):
        subset = [r for r in records if group == "all" or r["group"] == group]
        table = out[group] = {}
        by_engine = {}
        for engine in engines:
            rows = [r for r in subset if r["engine"] == engine]
            times = sorted(r["ms"] for r in rows if r["passed"])
            active = sorted(r["active_ms"] for r in rows if r["passed"])
            table[engine] = dict(active_p50=round(median(active),1) if active else None,
                                 active_p95=active[math.ceil(.95*len(active))-1] if active else None,n=len(rows), passed=len(times), traps=sum(r["traps"] for r in rows),
                                 p50=round(median(times),1) if times else None,
                                 p95=times[math.ceil(.95*len(times))-1] if times else None)
            for k in ["setup_ms","first_ms","remaining_ms"]:
                sample = [r[k] for r in rows if r[k] is not None]
                table[engine][k] = round(median(sample),1) if sample else None
                if k == "remaining_ms":
                    table[engine]["remaining_p95"] = (sorted(sample)[math.ceil(.95*len(sample))-1]
                                                       if sample else None)
            by_engine[engine] = {r["i"]:r["ms"] for r in rows if r["passed"]}
        for mode in ["dp", "cold", "warm", "named", "staged", "keys", "coldkeys", "previous"]:
            if mode not in engines:
                continue
            opponents = ["ff", "mini", "previous"]
            if mode == "staged":
                opponents.append("named")
            for e in opponents:
                if e == mode or e not in engines:
                    continue
                a, b = by_engine[mode], by_engine[e]
                table[mode + "_vs_" + e] = dict(Counter(
                    "win" if a[k] < b[k] else "loss" if a[k] > b[k] else "tie"
                    for k in a.keys() & b.keys()
                ))
                # Positive deltas are milliseconds saved on the same case.
                # Do not subtract independent medians or silently count failures as wins.
                pairs = a.keys() & b.keys()
                metrics = ["ms", "active_ms", "setup_ms"]
                if all(r["remaining_ms"] is not None for r in subset if r["passed"]):
                    metrics.append("remaining_ms")
                for metric in metrics:
                    times = {(r["engine"],r["i"]): r[metric] for r in subset if r["passed"]}
                    delta = [round(times[e,i] - times[mode,i], 1) for i in pairs]
                    table[f"{mode}_vs_{e}_{metric}"] = dict(
                        paired=len(delta), unpaired=len(subset)//len(engines)-len(delta),
                        win=sum(d>0 for d in delta), loss=sum(d<0 for d in delta),
                        tie=delta.count(0), saved_p50=round(median(delta),1) if delta else None)
    return out


if __name__ == "__main__":
    print(json.dumps(score(Path(sys.argv[1]), *sys.argv[2:]),indent=2))
