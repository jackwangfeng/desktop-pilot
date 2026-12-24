"""Score all requested workflows; accept only complete matched comparisons."""

import argparse
import csv
import json
from pathlib import Path
from statistics import median

TIERS = {"simple": "single", "medium": "form rename", "complex": "order menu transfer"}
WEB = {
    "simple": "epoch search python wolf wiki temp theme geo",
    "medium": "words todo iana miles length map percent",
    "complex": "time date giga calc soup",
}
CASES = {k: t for t, names in TIERS.items() for k in names.split()}
VARIANTS = {
    "learn": ["learn", "drive"],
    "new": ["replay", "fresh", "drive"],
    "layout": ["replay", "fresh", "drive"],
}


def save(path, rows):
    with path.open("w", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def summary(rows, engines):
    paired = [r for r in rows if all(r[e + "_ok"] for e in engines)]
    stats = [f"{e} {sum(r[e + '_ok'] for r in rows)}/{len(rows)}" for e in engines]
    times = [median(r[e + "_ms"] for r in paired) for e in engines] if paired else []
    print(*stats, "matched", len(paired), "median ms", *times)


def web(path):
    tiers = {k: t for t, names in WEB.items() for k in names.split()}
    rows = []
    grouped = {}
    with path.open(encoding="utf-8-sig") as data:
        for r in csv.DictReader(data):
            if "engine" in r:
                e = r["engine"]
                row = grouped.setdefault(r["task"], {"tier": tiers[r["task"]]})
                if e not in ("dp", "ff") or e + "_ok" in row:
                    raise ValueError("Unexpected or duplicate engine")
                row[e + "_ok"] = int(r["verified"])
                row[e + "_ms"] = (
                    float(r["stable_correct_ms"]) if row[e + "_ok"] else None
                )
                continue
            if r["suite"] != "web":
                continue
            row = {"tier": tiers[r["task"]], "task": r["task"], "run": r["run"]}
            for e in ("dp", "ff"):
                row[e + "_ok"] = int(r[e + "_ok"])
                row[e + "_ms"] = float(r[e + "_state_ms"]) if row[e + "_ok"] else None
            rows.append(row)
    rows.extend(grouped.values())
    if {r["tier"] for r in rows} != set(WEB):
        raise ValueError("Missing web difficulty tier")
    for t in WEB:
        print(t, end=" ")
        summary([r for r in rows if r["tier"] == t], ["dp", "ff"])


def score(folder, kinds):
    rows = []
    pairs = []
    for k in kinds:
        for v, engines in VARIANTS.items():
            pair = {"kind": k, "tier": CASES[k], "variant": v}
            for e in engines:
                r = json.loads((folder / f"{k}-{v}-{e}" / "result.json").read_text())
                if (r["kind"], r["variant"], r["engine"]) != (k, v, e):
                    raise ValueError("Mismatched run")
                stages = r["steps"]
                ok = (
                    r["verified"]
                    and r.get("status") == "done"
                    and not r.get("error")
                    and r.get("app_ms", -1) >= 0
                )
                if e != "drive":
                    ok = (
                        ok
                        and len(stages) == (2 if k == "menu" else 1)
                        and all(s["ok"] for s in stages)
                    )
                if e == "learn":
                    ok = ok and all(s.get("skill_saved") for s in stages)
                if e == "replay":
                    ok = ok and all(
                        s.get("skill_mode") == "replay"
                        and s["steps"]
                        and all(a["model_ms"] == 0 for a in s["steps"])
                        for s in stages
                    )
                rows.append(
                    {
                        "tier": CASES[k],
                        "kind": k,
                        "variant": v,
                        "engine": e,
                        "verified": int(r["verified"]),
                        "passed": int(ok),
                        "app_ms": r.get("app_ms"),
                        "return_ms": r.get("return_ms"),
                        "status": r.get("status"),
                        "error": str(r.get("error") or "").rpartition("\n")[2],
                    }
                )
                pair[e + "_ok"] = int(ok)
                pair[e + "_ms"] = r.get("app_ms")
            pairs.append(pair)
    save(folder / "results.csv", rows)
    for t in [*TIERS, "all"]:
        for phase in ("learn", "test"):
            selected = [
                p
                for p in pairs
                if (t == "all" or p["tier"] == t)
                and (p["variant"] == "learn") == (phase == "learn")
            ]
            if selected:
                print(t, phase, end=" ")
                summary(selected, VARIANTS[selected[0]["variant"]])
    return all(r["passed"] for r in rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--web", action="store_true")
    parser.add_argument("path", type=Path)
    parser.add_argument("kinds", nargs="*")
    args = parser.parse_args()
    if args.web:
        web(args.path)
    elif not score(args.path, args.kinds or list(CASES)):
        raise SystemExit(1)
