"""Score the one-field supplemental trials, including unavailable replays."""

import csv
import json
import sys
from pathlib import Path
from statistics import median

from PIL import Image, ImageChops
from skill_match import CASES


def score(root):
    rows = []
    for task in CASES:
        row = {"task": task}
        paths = {mode: root / f"{task}-{mode}" for mode in ("learn", "replay", "ff")}
        tables = []
        for mode, path in paths.items():
            data = json.loads((path / "result.json").read_text())
            if (task, mode) != (data["task"], data["engine"]):
                raise ValueError("task mismatch")
            for key in ("goal", "url"):
                if row.setdefault(key, data[key]) != data[key]:
                    raise ValueError("different tasks")
            ok = data["verified"]
            if ok and not (
                data["state_ok"]
                and data["samples"][-1][1]
                and data["final_path"] == data["url"]
                and (path / "final.png").is_file()
            ):
                raise ValueError("missing evidence")
            if mode == "replay" and (path / "teacher.json").exists():
                raise ValueError("model available in replay")
            if (
                mode != "ff"
                and data.get("skill", {}).get("ok")
                and (data["skill"]["skill_mode"] != mode or len(data["steps"]) != 1)
            ):
                raise ValueError("unexpected execution")
            if mode != "learn":
                tables.append(data["tables"][:1])
            row.update(
                {
                    mode + "_ok": int(ok),
                    mode + "_ms": data["samples"][-1][0] if ok else "",
                    mode + "_status": data.get("adapter_error")
                    or data.get("status")
                    or "error",
                    mode + "_started": int("started_ns" in data),
                    mode + "_exception": int("error" in data),
                    mode + "_controller_ms": data.get("elapsed_ms", ""),
                }
            )
        row["same_controls"] = int(bool(tables[0]) and tables[0] == tables[1])
        row["same_pixels"] = ""
        a, b = paths["replay"] / "00.png", paths["ff"] / "00.png"
        if a.is_file() and b.is_file():
            with Image.open(a) as x, Image.open(b) as y:
                row["same_pixels"] = int(
                    x.size == y.size
                    and not ImageChops.difference(
                        x.convert("RGB"), y.convert("RGB")
                    ).getbbox()
                )
        rows.append(row)
    with (root / "results.csv").open("w", newline="", encoding="utf-8-sig") as stream:
        w = csv.DictWriter(stream, fieldnames=rows[0])
        w.writeheader()
        w.writerows(rows)
    for mode in ("learn", "replay", "ff"):
        print(mode, sum(r[mode + "_ok"] for r in rows), "/", len(rows))
    paired = [r for r in rows if r["replay_ok"] and r["ff_ok"]]
    if paired:
        print(
            "matched",
            len(paired),
            "replay faster",
            sum(r["replay_ms"] < r["ff_ms"] for r in paired),
        )
        print(
            "median stable ms",
            *[median(r[m + "_ms"] for r in paired) for m in ("replay", "ff")],
        )
        print(
            "median paired reduction (%)",
            round(100 * median(1 - r["replay_ms"] / r["ff_ms"] for r in paired), 1),
        )


if __name__ == "__main__":
    score(Path(sys.argv[1]))
