"""Observe and operate the private Calc test window through DesktopPilot MCP."""

import asyncio
import base64
import json
import os
import sys
import time
from pathlib import Path
from xml.etree import ElementTree
from zipfile import ZipFile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


def formulas():
    with ZipFile("Order.ods") as f:
        root = ElementTree.fromstring(f.read("content.xml"))
    table = "{urn:oasis:names:tc:opendocument:xmlns:table:1.0}"
    office = "{urn:oasis:names:tc:opendocument:xmlns:office:1.0}"
    return {
        c.get(table + "formula"): c.get(office + "value")
        for c in root.iter(table + "table-cell")
        if c.get(table + "formula")
    }


async def run(session, record):
    await session.initialize()
    assert not formulas(), "expected blank totals"
    counter = 0

    async def call(name, args):
        nonlocal counter
        start = time.monotonic()
        result = await session.call_tool(name, args)
        print(
            counter,
            name,
            round((time.monotonic() - start) * 1000, 1),
            "ms",
            result.content[0].text,
        )
        counter += 1
        if result.isError:
            if record:
                raise RuntimeError(result.content[0].text)
            return None
        Path(f"step-{counter - 1}.png").write_bytes(
            base64.b64decode(result.content[1].data)
        )
        return result.structuredContent

    first = await call("observe", {})
    if record:
        # Coordinates learned in the interactive session on a 1024x768 Calc window.
        assert (first["width"], first["height"]) == (1024, 768)
        commands = iter(
            [
                "626 332",
                "174 89",
                "198 89",
                "363 331",
                "173 89",
                "198 89",
                "82 32",
                "end",
            ]
        )
    for _ in range(60):
        if record:
            await asyncio.sleep(0.85)  # leave time for viewers to see each step
            command = next(commands)
        else:
            command = input("x y[,x y] / observe / end > ").strip() or "observe"
        if command == "end":
            break
        if command == "observe" or record:
            first = await call("observe", {})
            if command == "observe":
                continue
        if not first:
            print("Observe again before clicking")
            continue
        coords = [list(map(int, p.split())) for p in command.split(",")]
        first = await call(
            "act",
            {
                "frame_id": first["frame_id"],
                "clicks": [
                    {
                        "x": x,
                        "y": y,
                        "guard": {"x": 0, "y": 100, "width": 900, "height": 410},
                    }
                    for x, y in coords
                ],
                "stable_ms": 120,
                "timeout_ms": 3000,
            },
        )
    actual = formulas()
    print("Saved", actual)
    if Path("expected.json").exists():
        assert actual == json.loads(Path("expected.json").read_text())["formulas"]
        return
    assert actual == {"of:=SUM([.B2:.B5])": "60", "of:=SUM([.D2:.D5])": "808"}


async def main():
    server = StdioServerParameters(
        command=os.environ["ROOT"] + "/target/release/desktop-pilot",
        args=["--mcp-calc", sys.argv[1]],
        env={k: os.environ[k] for k in ["DISPLAY", "XAUTHORITY", "DESKTOP_PILOT_XVFB"]},
    )
    recorder = None
    async with stdio_client(server) as (r, w), ClientSession(r, w) as session:
        if os.environ.get("RECORD") == "1":
            recorder = await asyncio.create_subprocess_exec(
                *[
                    "ffmpeg",
                    "-loglevel",
                    "error",
                    "-f",
                    "x11grab",
                    "-framerate",
                    "30",
                    "-video_size",
                    "1024x768",
                    "-i",
                    os.environ["DISPLAY"],
                    "-c:v",
                    "libx264",
                    "-crf",
                    "15",
                    "-pix_fmt",
                    "yuv420p",
                    "-movflags",
                    "+faststart",
                    "Calc.mp4",
                ],
                stdin=asyncio.subprocess.PIPE,
            )
        try:
            await run(session, recorder is not None)
        finally:
            if recorder:
                await asyncio.wait_for(recorder.communicate(b"q"), timeout=8)
                assert recorder.returncode == 0


asyncio.run(main())
