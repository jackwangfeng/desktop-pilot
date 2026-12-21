"""Audit paired tasks and persisted Office data, separately from planner status."""

import argparse
import csv
import json
from pathlib import Path
from statistics import median
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from verify_sheet import sheet_matches


def body(path):
    with ZipFile(path) as z:
        return ET.fromstring(z.read("content.xml")).find(".//{*}body")


def oracle(folder, r):
    if r["reverse"]:
        order = (folder / "Report.rtf").read_text().split("Order ")[1].split("}")[0]
        product = (folder / "Report.rtf").read_text().split("Product ")[1].split()[0]
        return sheet_matches(body(folder / "Orders.ods"), product, order)
    key = r["goal"].split("value for ")[1].split()[0]
    table = body(folder / "Orders.ods").find(".//{*}table")
    values = {}
    for row in table.iterfind(".//{*}table-row"):
        cells = ["".join(c.itertext()).strip() for c in row.findall("{*}table-cell")]
        if len(cells) > 1:
            values[cells[0]] = cells[1]
    return "".join(body(folder / "Report.odt").itertext()).strip() == values[key]


def score(root):
    rows = []
    paired = {}
    for path in sorted(root.glob("*.*/*result.json")):
        folder = path.parent
        label = folder.name.split(".")[0]
        mode, seed, engine = label.split("-")
        r = json.loads(path.read_text())
        assert r["seed"] == int(seed) and r["model"] == "coder390"
        assert r["planner"] == {"ff": "freefall", "dp": "desktop-pilot"}[engine]
        assert (
            not r["direct"] and not r["live"] and not r["video"] and not r["observer"]
        )
        key = (mode, seed)
        initial = (
            r["goal"],
            (folder / "00.png").read_bytes(),
            (folder / "Report.rtf").read_text(),
        )
        if key in paired:
            first = paired[key]["initial"]
            assert first[0] == initial[0] and first[2] == initial[2]
            if first[1] != initial[1]:
                import io

                from PIL import Image, ImageChops

                ims = [
                    Image.open(io.BytesIO(k[1])).convert("RGB")
                    for k in [initial, first]
                ]
                print(
                    label,
                    "initial frame difference",
                    ImageChops.difference(*ims).getbbox(),
                )
        success = bool(r.get("source_unchanged")) and oracle(folder, r)
        assert success == r["verified"], label
        logs = (root / (label + ".log")).read_text()
        denied = next(
            (
                line.split("DENIED ", 1)[1]
                for line in logs.splitlines()
                if "DENIED " in line
            ),
            "",
        )
        row = {
            "case": label,
            "verified": success,
            "elapsed_ms": r.get("elapsed_ms"),
            "saved_ms": r.get("saved_ms"),
            "turns": r.get("turns", len(r.get("requests", r["steps"]))),
            "stream": r.get("stream_actions", False),
            "fast": r.get("fast_office", False),
            "status": r.get("status", ""),
            "source_unchanged": r.get("source_unchanged"),
            "denied": denied,
            "errors": "; ".join(s["error"] for s in r["steps"] if s.get("error")),
        }
        print(label, success, row["elapsed_ms"], row["status"], row["errors"], denied)
        rows.append(row)
        pair = paired.setdefault(key, {"initial": initial})
        assert engine not in pair
        pair[engine] = row
    repeat = any(mode.startswith("repeat") for mode, seed in paired)
    expected = 4 if repeat else 6
    if len(paired) != expected or len(rows) != expected * 2:
        raise SystemExit(f"{len(rows)}/{2 * expected} trials. Comparison incomplete.")
    assert len({r["fast"] for r in rows}) == 1, "mismatched executor"
    with (root / "results.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    for eng in ("dp", "ff"):
        times = [p[eng]["elapsed_ms"] for p in paired.values() if p[eng]["verified"]]
        print(
            eng,
            len(times),
            "of",
            len(paired),
            "verified. Median among passes (ms)",
            median(times) if times else None,
        )
    for key, p in paired.items():
        if p["ff"]["verified"] and p["dp"]["verified"]:
            print(key, "paired ms dp/ff", p["dp"]["elapsed_ms"], p["ff"]["elapsed_ms"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("folder", type=Path)
    score(parser.parse_args().folder)
