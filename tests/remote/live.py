"""Drive the real viewer with X11 events and verify the remote GTK receipt."""

import asyncio
import json
import os
import re
import sys
import tkinter as tk
from pathlib import Path

from live_channel import Remote
from pilot_live import Pilot
from window_delta import Encoder

folder = Path(os.environ["RUN"])


async def key(*args):
    proc = await asyncio.create_subprocess_exec("xdotool", *args)
    if await proc.wait():
        raise RuntimeError(args)


async def until(predicate):
    async with asyncio.timeout(25):
        while not predicate():
            await asyncio.sleep(0.02)


async def scenario(app):
    await until(lambda: app.state)
    await asyncio.sleep(0.7)
    await key("windowfocus", "--sync", str(app.root.winfo_id()))
    await key("key", "F8")
    await until(lambda: app.model is not None)
    await key("key", "Escape")
    await until(lambda: any(e["event"] == "discard_after_takeover" for e in app.events))
    if any(e["event"] == "action" for e in app.events):
        raise RuntimeError("late action")
    await key("mousemove", "350", "317", "click", "1")
    await key("type", "--delay", "160", "123")
    await key("key", "Return")
    await until(lambda: any(e.get("by") == "human" and e["ok"] for e in app.events))
    await asyncio.sleep(0.6)
    (folder / "move").touch()
    await until(lambda: app.state["window"]["rect"][0] == 280)
    await asyncio.sleep(0.6)
    await key("key", "F8")
    await until(lambda: any(e["event"] == "model_done" for e in app.events))
    await asyncio.sleep(0.8)
    (number,) = [
        x["name"] for x in app.state["controls"] if re.fullmatch("[0-9]{6}", x["name"])
    ]
    if (
        not any(x["name"] == "Verified" for x in app.state["controls"])
        or (folder / "receipt").read_text() != number
    ):
        raise RuntimeError("verification failed")
    if [e["op"] for e in app.events if e.get("by") == "ai" and e["ok"]] != [
        "set_text",
        "invoke",
    ]:
        raise RuntimeError("unexpected actions")
    app.close()


async def main():
    remote = await Remote.connect(folder / "controls.sock")
    app = Pilot(
        tk.Tk(),
        remote,
        int(sys.argv[1]),
        "Replace the Ticket number field with the six-digit ticket shown above it, then click Verify once. Return done when Verified is shown.",
    )
    samples = []
    baseline = Encoder()

    def measure(image, state, stats):
        # Same sampled window, JSON and metadata; substitute a full PNG for the video field.
        full = baseline.encode(image, None)
        full["seq"] = stats["seq"]
        full_size = (
            stats["bytes"]
            - stats["video_bytes"]
            + len(json.dumps(full, separators=(",", ":")))
        )
        samples.append(
            {
                **stats,
                "full": full_size,
                "dedup": stats["bytes"] if stats["kind"] == "same" else full_size,
                "position": state["window"]["rect"][:2],
            }
        )
        if stats["kind"] != "same":
            image.save(folder / f"frame-{stats['seq']}.png")

    app.on_frame = measure
    result = {"verified": False, "samples": samples, "events": app.events}
    try:
        async with asyncio.TaskGroup() as tg:
            tg.create_task(scenario(app))
            tg.create_task(app.run())
        result["totals"] = {
            k: sum(s[k] for s in samples) for k in ("bytes", "full", "dedup", "request")
        }
        result["verified"] = True
    finally:
        (folder / "result.json").write_text(json.dumps(result, indent=2))


asyncio.run(main())
