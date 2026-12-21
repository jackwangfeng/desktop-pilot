"""Offline video tests with real capture/encoding and an instrumented inference transport."""

import asyncio
import base64
import io
import json
import os
import subprocess
import tempfile
import unittest
from contextlib import asynccontextmanager
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from desktop_agent import run
from PIL import Image
from video_stream import WINDOW, encode, private_display


class Transport:
    def __init__(self):
        self.stdin = self.stdout = self
        self.pending = None
        self.watches = 0
        self.actions = iter(
            [
                '["focus","Writer","456"]',
                '["replace","456"]',
                '["key","ctrl+s"]',
                '["done"]',
            ]
        )

    def write(self, line):
        if self.pending is not None:
            raise AssertionError("overlapping requests")
        request = json.loads(line)
        movie = base64.b64decode(request["video"])
        if movie[4:8] != b"ftyp" or "png" in request:
            raise AssertionError("expected MP4 only")
        self.pending = request

    async def drain(self):
        pass

    async def readline(self):
        await asyncio.sleep(0.24)
        pending, self.pending = self.pending, None
        if pending["prompt"].startswith("Task:"):
            text = next(self.actions)
        else:
            self.watches += 1
            text = "WRITER"
        return json.dumps({"text": text, "tokens": 0}).encode()


class Session:
    def __init__(self):
        buf = io.BytesIO()
        Image.new("RGB", (1024, 768), "white").save(buf, format="PNG")
        self.png = base64.b64encode(buf.getvalue()).decode()
        self.n = 0
        self.window = "Calc"

    async def call_tool(self, name, args):
        if name != "observe":
            if args["frame_id"] != self.n:
                raise AssertionError("stale input")
            if args["kind"] == "focus":
                self.window = args["value"]
            await asyncio.sleep(0.35)
        self.n += 1
        return SimpleNamespace(
            isError=False,
            structuredContent={"window": self.window, "frame_id": self.n},
            content=[None, SimpleNamespace(data=self.png)],
        )


class VideoTests(unittest.IsolatedAsyncioTestCase):
    def test_private_only(self):
        with (
            patch.dict(os.environ, {"DISPLAY": ":99", "DESKTOP_PILOT_XVFB": ":98"}),
            self.assertRaises(RuntimeError),
        ):
            private_display()

    def test_codec(self):
        movie = encode(
            [Image.new("RGB", (128, 96), c) for c in ("red", "blue", "green", "black")],
            128,
        )
        decoded = subprocess.check_output(
            [
                "ffmpeg",
                "-loglevel",
                "error",
                "-i",
                "pipe:0",
                "-vf",
                "scale=1:1",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ],
            input=movie,
        )
        self.assertEqual(len(decoded), 12)
        self.assertGreater(decoded[0], 200)
        self.assertGreater(decoded[5], 200)
        self.assertGreater(decoded[7], 90)
        self.assertLess(max(decoded[-3:]), 5)

    async def test_pipeline(self):
        transport = Transport()

        @asynccontextmanager
        async def connect():
            yield transport

        with (
            tempfile.TemporaryDirectory() as folder,
            patch("desktop_agent.connection", connect),
        ):
            trace = []
            await run(Session(), "offline test", Path(folder), trace, video=True)
            report = json.loads((Path(folder) / "video.json").read_text())
            self.assertEqual(len(trace), 4)
            self.assertGreaterEqual(transport.watches, 2)
            self.assertGreater(report["overlap_ms"], 0)
            self.assertGreater(report["samples"], WINDOW)
            for c in report["clips"]:
                self.assertGreater(c["samples_during_inference"], 0)
                self.assertLess(c["last"] - c["first"], WINDOW)
                for action in trace:
                    self.assertTrue(
                        c["sent_ms"] >= action["received_ms"]
                        or c["received_ms"] <= action["sent_ms"]
                    )


if __name__ == "__main__":
    unittest.main()
