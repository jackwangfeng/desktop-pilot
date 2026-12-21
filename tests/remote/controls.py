"""Control the remote GTK app using AT-SPI metadata alone, with VNC for playback."""

import asyncio
import json
import os
import re
import sys
import time
from pathlib import Path

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from remote_viewer import viewer_args

folder = Path(os.environ["RUN"])


def one(frame, name):
    (item,) = [x for x in frame["controls"] if x["name"] == name]
    return item


async def main():
    viewer = await asyncio.create_subprocess_exec(*viewer_args(folder / "vnc.sock"))
    try:
        await asyncio.sleep(1)
        p = StdioServerParameters(
            command=sys.executable,
            args=["scripts/control_client.py", str(folder / "controls.sock")],
        )
        async with stdio_client(p) as (r, w), ClientSession(r, w) as client:
            await client.initialize()
            await exercise(client, viewer)
    finally:
        if viewer.returncode is None:
            viewer.terminate()
        await viewer.wait()


async def exercise(client, viewer):
    async def call(tool, **kwargs):
        result = await client.call_tool(tool, kwargs)
        if result.isError:
            raise RuntimeError(result.content[0].text)
        return result.structuredContent or json.loads(result.content[0].text)

    trace = []

    async def observe():
        start = time.monotonic()
        frame = await call("remote_observe")
        if not frame["ok"]:
            raise RuntimeError(frame)
        trace.append(
            {
                "ms": round((time.monotonic() - start) * 1000, 1),
                "observation": frame,
            }
        )
        print(frame["window"])
        return frame

    async def action(frame, name, op, expected=None, **kwargs):
        reply = await call(
            "remote_act",
            frame=frame["frame"],
            control_id=one(frame, name)["id"],
            op=op,
            **kwargs,
        )
        print(name, reply)
        trace.append({"name": name, "op": op, "reply": reply})
        if reply.get("error") != expected or reply["ok"] != (expected is None):
            raise RuntimeError(reply)

    async def inject(name):
        flag = folder / name
        flag.touch()
        async with asyncio.timeout(3):
            while flag.exists():
                await asyncio.sleep(0.05)
        await asyncio.sleep(0.3)

    first = await observe()
    (number,) = [
        x["name"]
        for x in first["controls"]
        if x["role"] == "label" and re.fullmatch("[0-9]{6}", x["name"])
    ]
    await inject("move")
    await action(first, "Ticket number", "set_text", "stale_controls", value="wrong")
    moved = await observe()
    if moved["window"]["rect"] == first["window"]["rect"]:
        raise RuntimeError("move failed")
    await action(moved, "Ticket number", "set_text", value=number)
    await action(moved, "Ticket number", "set_text", "expired_frame", value="wrong")
    before = await observe()
    await inject("disable")
    await action(before, "Verify", "invoke", "stale_controls")
    disabled = await observe()
    await action(disabled, "Verify", "invoke", "invalid_action")
    await inject("enable")
    await action(await observe(), "Verify", "invoke")
    await asyncio.sleep(0.8)
    one(await observe(), "Verified")
    if (folder / "receipt").read_text() != number or viewer.returncode is not None:
        raise RuntimeError("unverified")

    (folder / "result.json").write_text(
        json.dumps({"verified": True, "trace": trace}, indent=2)
    )


asyncio.run(main())
