"""Integration and warm latency benchmark using the official Python MCP SDK."""

import asyncio
import base64
import io
import json
import math
import os
import shutil
import sys
import time

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from PIL import Image


def button(result, done):
    assert not result.isError, result.content[0]
    item = result.content[1]
    assert item.mimeType == "image/png"
    img = Image.open(io.BytesIO(base64.b64decode(item.data))).convert("RGB")
    assert img.size == (480, 280)
    color = (8, 118, 87) if done else (48, 90, 232)
    xs = [x for x in range(img.width) if img.getpixel((x, 201)) == color]
    assert len(xs) == 178, (xs[:4], img.getpixel((60, 201)))
    return {"x": round(sum(xs) / len(xs)), "y": 223}


async def verify(session):
    await session.initialize()
    assert [t.name for t in (await session.list_tools()).tools] == ["observe", "act"]
    first = await session.call_tool("observe", {})
    a = button(first, False)
    n = first.structuredContent["frame_id"]

    async def expect(name, args, err):
        result = await session.call_tool(name, args)
        assert result.isError and json.loads(result.content[0].text)["error"] == err

    await expect(
        "act", {"frame_id": n, "clicks": [a, {"x": 480, "y": 1}]}, "invalid_clicks"
    )
    await expect("observe", {"after_frame": n, "timeout_ms": 50}, "total_timeout")
    await expect(
        "act",
        {
            "frame_id": n,
            "clicks": [{"x": 5, "y": 5}, a],
            "stable_ms": 5,
            "timeout_ms": 80,
        },
        "total_timeout",
    )
    await expect("act", {"frame_id": n, "clicks": [a]}, "stale_frame")
    fresh = await session.call_tool("observe", {})
    assert button(fresh, False) == a
    n = fresh.structuredContent["frame_id"]

    # Start background capture, leave it idle, then inspect its counters.
    await expect("observe", {"fps": 200}, "invalid_fps")
    await expect(
        "observe",
        {"watch": {"region": {"x": 0, "y": 0, "width": 1, "height": 1}}},
        "after_frame_required",
    )
    for fps in (30, 60):
        active = await session.call_tool("observe", {"fps": fps})
        start = active.structuredContent["monitor"]
        await asyncio.sleep(0.6)
        roi = {"x": 24, "y": 190, "width": 432, "height": 70}
        cropped = await session.call_tool("observe", {"crop": roi})
        meta = cropped.structuredContent
        assert meta["image_region"] == roi
        assert Image.open(
            io.BytesIO(base64.b64decode(cropped.content[1].data))
        ).size == (432, 70)
        stats = meta["monitor"]
        samples = stats["samples"] - start["samples"]
        print(
            "monitor target",
            fps,
            "observed",
            round(samples * 1000 / (stats["uptime_ms"] - start["uptime_ms"]), 1),
        )
        assert stats["fps"] == fps and samples >= 5
        n = meta["frame_id"]
    outside = {"x": 0, "y": 0, "width": 16, "height": 16}
    invalid = dict(outside, x=479)
    await expect(
        "act", {"frame_id": n, "clicks": [a, dict(a, guard=invalid)]}, "invalid_region"
    )
    await expect(
        "act",
        {
            "frame_id": n,
            "clicks": [dict(a, watch={"region": outside, "min_pixels": 257})],
        },
        "invalid_threshold",
    )
    # Clicking Confirm changes a different region. Reset must not be dispatched.
    reset = {"x": 480 - a["x"], "y": 223}
    await expect(
        "act",
        {
            "frame_id": n,
            "clicks": [dict(a, watch={"region": outside}), reset],
            "timeout_ms": 200,
        },
        "total_timeout",
    )
    current = await session.call_tool("observe", {})
    b = button(current, True)
    refreshed = await session.call_tool(
        "act",
        {
            "frame_id": current.structuredContent["frame_id"],
            "clicks": [dict(b, guard=roi, watch={"region": roi, "min_pixels": 500})],
            "stable_ms": 20,
        },
    )
    assert button(refreshed, False) == a
    assert refreshed.structuredContent["monitor"]["changes"] >= 2
    if "--wine" not in sys.argv and shutil.which("tesseract"):
        # Deliberately wrong expected text. The first click is allowed, the second must not run.
        label = {"x": 22, "y": 74, "width": 320, "height": 45}
        await expect(
            "act",
            {
                "frame_id": refreshed.structuredContent["frame_id"],
                "clicks": [dict(a, ocr={"region": label, "equals": "WRONG"}), b],
            },
            "text_mismatch",
        )
        current = await session.call_tool("observe", {})
        assert button(current, True) == b
        assert (
            button(
                await session.call_tool(
                    "act",
                    {"frame_id": current.structuredContent["frame_id"], "clicks": [b]},
                ),
                False,
            )
            == a
        )
    fresh = await session.call_tool("observe", {"fps": 0})
    assert fresh.structuredContent["monitor"] is None
    n = fresh.structuredContent["frame_id"]

    async def act(clicks, stable=24):
        nonlocal n
        res = await session.call_tool(
            "act", {"frame_id": n, "clicks": clicks, "stable_ms": stable}
        )
        assert not res.isError, res.content[0]
        meta = res.structuredContent
        assert len(meta["steps"]) == len(clicks) and all(
            s["verified"] for s in meta["steps"]
        )
        n = meta["frame_id"]
        return res

    b = button(await act([a]), True)
    assert a != b
    assert button(await act([b]), False) == a
    for stable in (24, 0):
        samples = [[], []]
        for i in range(33):
            for split in (i % 2, 1 - i % 2):
                start = time.monotonic_ns()
                if split:
                    mid = await act([a], stable)
                    final = await act([b], stable)
                else:
                    final = await act([a, b], stable)
                elapsed = (time.monotonic_ns() - start) / 1e6
                if split:
                    assert button(mid, True) == b
                assert button(final, False) == a
                if i >= 3:
                    samples[split].append(elapsed)
        for mode, values in zip(("batch", "split"), samples):
            print(
                mode,
                "stable_ms",
                stable,
                "n",
                len(values),
                "p50/p95 ms",
                [
                    round(sorted(values)[math.ceil(q * len(values)) - 1], 3)
                    for q in (0.50, 0.95)
                ],
                flush=True,
            )


async def main():
    if "--wine" in sys.argv:
        assert os.environ.get("WINEPREFIX") and os.environ.get(
            "DISPLAY"
        ) == os.environ.get("DESKTOP_PILOT_XVFB")
        server = StdioServerParameters(
            command="wine",
            args=[
                "target/x86_64-pc-windows-gnu/release/desktop-pilot.exe",
                "--mcp-demo",
            ],
            env={
                k: os.environ[k]
                for k in ["DISPLAY", "XAUTHORITY", "WINEPREFIX", "WINEDEBUG"]
            },
        )
    else:
        server = StdioServerParameters(command="./scripts/mcp-demo.sh")
    async with stdio_client(server) as (r, w), ClientSession(r, w) as session:
        await verify(session)


asyncio.run(main())
