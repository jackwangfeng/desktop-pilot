"""Join independently checked macOS app events to Freefall Brain logs by session."""

import csv
import json
import sys
from pathlib import Path
from statistics import median


def score(folder):
    rows = [json.loads(line) for line in (folder / "log").read_text().splitlines()]
    if (
        not rows
        or [r["trial"] for r in rows] != list(range(len(rows)))
        or len({r["session"] for r in rows}) != len(rows)
    ):
        raise ValueError("missing or duplicate trial")
    path = folder / "routine.json"
    saved = path.exists()
    plan = json.loads(path.read_text()) if saved else None
    if saved and (plan.get("target") != "FixtureApp" or not plan["steps"]):
        raise ValueError("invalid routine")
    for r in rows:
        session = r.pop("session")
        messages = [
            json.loads(l)
            for l in (folder / "runs" / (session + ".jsonl")).read_text().splitlines()
        ]
        done = [m for m in messages if m["type"] == "run_done"]
        if len(done) > 1:
            raise ValueError("multiple tasks per session")
        result = done[0] if done else {}
        starts = [m["t"] for m in messages if m["type"] == "task_start"]
        duration = (
            round((result["t"] - starts[0]) * 1000, 1)
            if len(starts) == 1 and done
            else None
        )
        r.update(
            saved=saved,
            plan_steps=len(plan["steps"]) if saved else None,
            brain_ms=duration,
            status=result.get("status", "incomplete"),
            turns=result.get("turns"),
            commands=result.get("commands"),
        )
        if r["trial"] == 0:
            r["outcome"] = (
                "learned"
                if saved and r["verified"] and r["status"] == "done"
                else ("not_saved" if r["verified"] else "failed")
            )
        elif not saved:
            if messages:
                raise ValueError("unexpected execution without saved plan")
            continue
        elif (
            r["turns"] == 0
            and duration is not None
            and result.get("commands") == len(plan["steps"])
            and result.get("summary") == "Routine finished"
            and r["app_ms"] is not None
            and r["app_ms"] >= 0
            and not any(m["type"] == "turn" for m in messages)
            and r["status"] == "done"
            and r["verified"]
        ):
            r["outcome"] = "replayed"
        elif any(m["type"] == "turn" for m in messages):
            r["outcome"] = "replanned"
        else:
            r["outcome"] = "failed"
        yield r


def report(paths):
    rows = []
    for batch, p in enumerate(paths, 1):
        group = list(score(p))
        times = [r["app_ms"] for r in group if r["outcome"] == "replayed"]
        print(
            group[0]["kind"],
            group[0]["outcome"],
            group[0]["app_ms"],
            len(times),
            "/",
            len(group) - 1,
            median(times) if times else "-",
            file=sys.stderr,
        )
        for row in group:
            row["batch"] = batch
        rows.extend(group)
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    report([Path(p) for p in sys.argv[1:]])
