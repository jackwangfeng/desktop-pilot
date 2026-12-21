"""Local, unmodified MiniWoB++ tasks scored by their own episode functions."""

import asyncio
import csv
import functools
import json
import os
import sys
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from sites import test

TASKS = (
    "click-button",
    "click-link",
    "click-button-sequence",
    "enter-text",
    "click-checkboxes",
    "search-engine",
)
SEEDS = (2467, 9151) if os.getenv("MINI_FRESH") == "1" else (137, 821)


if os.getenv("MINI_SEEDS"):
    SEEDS = tuple(map(int, os.environ["MINI_SEEDS"].split()))


def score(root):
    with (root / "results.csv").open("w") as f:
        writer = csv.writer(f)
        writer.writerow(
            [
                "task",
                "seed",
                "engine",
                "verified",
                "raw",
                "reward",
                "elapsed_ms",
                "status",
                "goal",
            ]
        )
        for task in TASKS:
            for seed in SEEDS:
                goals = set()
                for engine in ("dp", "ff"):
                    (file,) = root.glob(f"{task}-{seed}-{engine}.*/result.json")
                    r = json.loads(file.read_text())
                    if r.get("goal"):
                        goals.add(r["goal"])
                    writer.writerow(
                        [
                            task,
                            seed,
                            engine,
                            int(r["verified"]),
                            r.get("raw"),
                            r.get("reward"),
                            r.get("elapsed_ms"),
                            r.get("status", "error"),
                            r.get("goal"),
                        ]
                    )
                if len(goals) > 1:
                    raise ValueError("different tasks")


if __name__ == "__main__":
    if len(sys.argv) == 2:
        score(Path(sys.argv[1]))
        sys.exit()
    task, seed, engine, port = sys.argv[1:]
    assert task in TASKS and int(seed) in SEEDS
    folder = Path(os.environ["RUN"])
    result = {
        "task": task,
        "seed": int(seed),
        "engine": engine,
        "tables": [],
        "steps": [],
        "verified": False,
    }
    handler = functools.partial(
        SimpleHTTPRequestHandler, directory="target/miniwob-upstream/miniwob/html"
    )
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            result["url"] = f"http://127.0.0.1:{server.server_port}/miniwob/{task}.html"
            asyncio.run(test(task, engine, port, folder, result))
        finally:
            server.shutdown()
            (folder / "result.json").write_text(json.dumps(result, indent=2))
            print(
                task,
                seed,
                engine,
                result["verified"],
                result.get("raw"),
                result.get("elapsed_ms"),
            )
