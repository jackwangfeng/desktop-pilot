"""Freeze randomized, offline-after-load browser tasks before either engine runs."""

import asyncio
import csv
import json
import os
import secrets
import sys
import traceback
from pathlib import Path


def draw():
    n = lambda a, b: a + secrets.randbelow(b - a + 1)
    terms = [
        "orchid",
        "amber",
        "forest",
        "sunset",
        "paper",
        "forest",
        "lighthouse",
        "garden",
        "harbor",
        "rainfall",
    ]
    rows = {}
    for key, url, selector in [
        ("package", "https://pypi.org/", "#search"),
        ("encyclopedia", "https://www.wikipedia.org/", "#searchInput"),
    ]:
        q = " ".join(secrets.SystemRandom().sample(sorted(set(terms)), 2))
        rows[key] = [
            "simple",
            url,
            f"Type exactly {q} into the search box. Do not submit.",
            f"document.querySelector('{selector}').value==='{q}'",
            selector,
        ]
    for key, path, units, x in [
        ("weight", "weight-and-mass/kg-to-lbs", "kilograms to pounds", n(12, 93)),
        (
            "temperature",
            "temperature/fahrenheit-to-celsius",
            "degrees Fahrenheit to Celsius",
            n(36, 112),
        ),
    ]:
        y = x * 2.20462262185 if key == "weight" else (x - 32) / 1.8
        rows[key] = [
            "medium",
            f"https://www.unitconverters.net/{path}.htm",
            f"Use the From field to convert {x} {units}. Leave the live result displayed without submitting.",
            f"+document.querySelector('#ucfrom').value==={x} && Math.abs(+document.querySelector('#ucto').value-{y})<0.01",
            "#ucfrom,#ucto",
        ]
    age, feet, inch, weight = n(31, 50), 6, n(1, 8), n(171, 200)
    rows["measure"] = [
        "complex",
        "https://www.calculator.net/bmi-calculator.html",
        f"Use US units. Set age to {age}, select Female, and enter {feet} feet {inch} inches and {weight} pounds. Do not calculate.",
        f"document.querySelector('#csex2').checked && ['cage','cheightfeet','cheightinch','cpound'].map(id=>+document.getElementById(id).value).join(',')==='{age},{feet},{inch},{weight}'",
        "#cage,label[for=csex2],#cheightfeet,#cheightinch,#cpound",
    ]
    amount, years, months, rate = n(21, 76) * 1000, n(3, 9), n(1, 10), n(3, 8) + 0.5
    rows["duration"] = [
        "complex",
        "https://www.calculator.net/loan-calculator.html",
        f"In the first amortized loan form fill the amount {amount}, interest {rate} percent, and term {years} years and {months} months. Do not calculate.",
        f"['cloanamount','cloanterm','cloantermmonth','cinterestrate'].map(id=>+document.getElementById(id).value.replaceAll(',','')).join(',')==='{amount},{years},{months},{rate}'",
        "#cloanamount,#cloanterm,#cloantermmonth,#cinterestrate",
    ]
    return rows


def score(root, rows):
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "tier",
            "task",
            "engine",
            "verified",
            "stable_ms",
            "return_ms",
            "status",
            "error",
            "goal",
            "url",
        ]
    )
    for k, (tier, url, goal, *_) in rows.items():
        for e in ("dp", "ff", "drive"):
            r = json.loads((root / f"{k}-{e}" / "result.json").read_text())
            if (r["task"], r["engine"], r["goal"]) != (k, e, goal):
                raise ValueError("mismatched run")
            writer.writerow(
                [
                    tier,
                    k,
                    e,
                    int(r["verified"]),
                    r["samples"][-1][0] if r["verified"] else None,
                    r.get("elapsed_ms"),
                    r.get("status"),
                    bool(r.get("error")),
                    goal,
                    url,
                ]
            )


if __name__ == "__main__":
    root = Path(sys.argv[1])
    manifest = root / "cases.json"
    if sys.argv[2] == "draw":
        with manifest.open("x") as f:
            json.dump(draw(), f, indent=2)
        sys.exit()
    cases = json.loads(manifest.read_text())
    if sys.argv[2] == "score":
        score(root, cases)
        sys.exit()
    import sites
    from drive import run as native

    task, engine, port = sys.argv[2:]
    _, url, goal, check, required = cases[task]
    sites.CASES[task] = (url, goal, check)
    sites.REQUIRED[task] = required
    native.token = os.environ.pop("FREEFALL_OWNER_TOKEN")
    if engine == "drive":
        sites.operate = native.native
    folder = root / f"{task}-{engine}"
    folder.mkdir(mode=0o700)
    result = {
        "task": task,
        "engine": engine,
        "goal": goal,
        "tables": [],
        "steps": [],
        "samples": [],
        "verified": False,
    }
    try:
        asyncio.run(sites.test(task, engine, port, folder, result))
    except Exception:  # noqa: BLE001 - preserve all results
        result["error"] = traceback.format_exc()
        print(result["error"])
    (folder / "result.json").write_text(json.dumps(result, indent=2))
    print(task, engine, result["verified"], result.get("status"))
