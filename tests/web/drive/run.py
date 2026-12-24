"""Browser scorer for the Freefall Linux library Drive test host."""

import asyncio
import json
import os
import sys
import time
import traceback
from pathlib import Path

import sites
from timing import start_timer


async def native(_p, read, check, result, folder, engine, goal, port, url, call):
    env = {
        **os.environ,
        "HOME": str(folder.parent / "home"),
        "FREEFALL_OWNER_TOKEN": token,
    }
    proc = await asyncio.create_subprocess_exec(
        "target/drive-xvfb",
        "--consent-xvfb-bw",
        env=env,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        ready = await asyncio.wait_for(proc.stdout.readline(), 12)
        if ready.strip() != b"READY":
            raise RuntimeError("session refused")
        finish = await start_timer(call, check)
        result["started_ns"] = time.time_ns()
        t = time.monotonic()
        out, _ = await asyncio.wait_for(proc.communicate((goal + "\n").encode()), 34)
        result.update(
            elapsed_ms=round((time.monotonic() - t) * 1000),
            status=out.decode().strip() or "error",
        )
        await asyncio.sleep(0.4)
        result["samples"] = await finish()
        result["final_path"] = await read("location.origin+location.pathname")
        result["verified"] = (
            result["final_path"] == url
            and await read(check) is True
            and result["samples"][-1][1]
        )
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()


if __name__ == "__main__":
    token = os.environ.pop("FREEFALL_OWNER_TOKEN")
    task = sys.argv[1]
    folder = Path(os.environ["RUN"])
    result = {"task": task, "engine": "drive", "verified": False, "samples": []}
    sites.operate = native
    try:
        asyncio.run(sites.test(task, "drive", 0, folder, result))
    except Exception:  # noqa: BLE001 - keep failed tasks
        result["error"] = traceback.format_exc()
        print(result["error"])
    (folder / "result.json").write_text(json.dumps(result, indent=2))
    print(task, result["verified"], result.get("status"), result["samples"][-1:])
