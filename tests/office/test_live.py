"""BW worker regression tests without SSH or a GPU."""

import asyncio
import threading
import unittest
from unittest.mock import patch

from bw_live import pack
from bw_live_server import Vision
from PIL import Image

PNG = pack(Image.new("RGB", (384, 288), "blue"))


class LiveTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.service = Vision("watch", None)

    def frame(self, n, changed=False):
        self.service.receive(
            dict(op="frame", seq=n, at=n * 167, **({"png": PNG} if changed else {}))
        )

    def test_ring(self):
        with self.assertRaises(ValueError):
            self.frame(1)
        for n in range(1, 30):
            self.frame(n, n == 1)
        self.assertEqual(len(self.service.frames), 12)
        with self.assertRaises(ValueError):
            self.frame(29)
        self.frame(100)
        self.assertEqual(len(self.service.frames), 1)

    async def test_priority_and_idle(self):
        started = threading.Event()
        release = threading.Event()
        events = asyncio.Queue()
        calls = []

        def infer(item):
            calls.append("video" if "video" in item else "decision")
            if len(calls) == 1:
                started.set()
                release.wait(2)
            return {"text": "ok", "tokens": 2}

        with (
            patch("bw_live_server.infer", infer),
            patch("bw_live_server.encode", return_value=b"mp4"),
            patch("bw_live_server.emit", lambda **msg: events.put_nowait(msg)),
        ):
            worker = asyncio.create_task(self.service.work())
            try:
                for n in range(1, 5):
                    self.frame(n, n == 1)
                self.assertTrue(await asyncio.to_thread(started.wait, 1))
                for n in range(5, 10):
                    self.frame(n, n == 5)
                self.service.receive(
                    {"op": "ask", "id": 3, "png": PNG, "prompt": "read"}
                )
                release.set()
                messages = [await asyncio.wait_for(events.get(), 1) for _ in range(3)]
                self.assertEqual(messages[0]["newest"], 9)
                self.assertEqual(messages[1]["id"], 3)
                self.assertEqual(messages[2]["last"], 9)
                for n in range(10, 30):
                    self.frame(n)
                await asyncio.sleep(0.05)
                self.assertEqual(calls, ["video", "decision", "video"])
            finally:
                release.set()
                worker.cancel()
                await asyncio.gather(worker, return_exceptions=True)


if __name__ == "__main__":
    unittest.main()
