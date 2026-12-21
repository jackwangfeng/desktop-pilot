"""Bounded rolling H.264 inference for the private 1024x768 Xvfb demo."""

import asyncio
import base64
import io
import json
import os
import re
from collections import deque
from contextlib import asynccontextmanager, nullcontext
from dataclasses import dataclass
from pathlib import Path
from time import monotonic

from bw_session import connection
from PIL import Image, ImageGrab
from video_codec import encode

FPS = 12
WINDOW = 24
STRIDE = 2
OBSERVE = (
    "Describe the transition between the first and last frames. Choose one label. "
    "Use CALC or WRITER for no application switch, CALC_TO_WRITER or WRITER_TO_CALC "
    "for a switch, OTHER when unclear. Spreadsheet grid means Calc, paper page means Writer."
)
LABELS = "CALC|WRITER|CALC_TO_WRITER|WRITER_TO_CALC|OTHER"


def private_display():
    display = os.environ.get("DESKTOP_PILOT_XVFB", "")
    if display != os.environ.get("DISPLAY") or not re.fullmatch(r":[0-9]+", display):
        raise RuntimeError("private Xvfb required")
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text())
    if Path(f"/proc/{pid}/exe").resolve().name != "Xvfb":
        raise RuntimeError("Xvfb required")
    return display


def grab(display):
    image = ImageGrab.grab(xdisplay=display)
    if image.size != (1024, 768):
        raise RuntimeError("unexpected Xvfb dimensions")
    return image.convert("RGB")


@dataclass(frozen=True)
class Frame:
    seq: int
    at: float
    image: Image.Image


class Stream:
    def __init__(self, folder, prompt, grammar):
        self.folder = folder
        self.prompt = prompt
        self.grammar = grammar
        self.frames = deque(maxlen=WINDOW)
        self.changed = asyncio.Event()
        self.started = monotonic()
        self.log = []
        self.actions = []
        self.seq = 0
        self.lock = asyncio.Lock()
        self.skipped = 0
        self.display = private_display()

    def ms(self, t=None):
        return round(((t if t is not None else monotonic()) - self.started) * 1000)

    async def capture(self):
        while True:
            at = monotonic()
            img = await asyncio.to_thread(grab, self.display)
            self.seq += 1
            self.frames.append(Frame(self.seq, at, img))
            self.changed.set()
            await asyncio.sleep(max(0, 1 / FPS - (monotonic() - at)))

    async def wait_after(self, seq):
        while self.seq <= seq:
            self.changed.clear()
            await self.changed.wait()

    async def watch(self, bw):
        previous = 0
        while True:
            # One outstanding request. Skip backlog and take the latest window.
            await self.wait_after(previous + 6)
            clip = list(self.frames)[::-STRIDE][::-1]
            if len(clip) % 2:
                clip = clip[1:]
            previous = clip[-1].seq
            movie = await asyncio.to_thread(encode, [f.image for f in clip], 384)
            request = {
                "model": "coder390",
                "video": base64.b64encode(movie).decode(),
                "prompt": self.prompt,
                "grammar": self.grammar,
                "max_tokens": 32,
            }
            async with self.lock:
                if monotonic() - clip[-1].at > 0.9:
                    self.skipped += 1
                    continue
                sent = self.ms()
                sent_seq = self.seq
                bw.stdin.write(json.dumps(request).encode() + b"\n")
                await bw.stdin.drain()
                line = await asyncio.wait_for(bw.stdout.readline(), 12)
                if not line:
                    raise RuntimeError("BW video stream disconnected")
                reply = json.loads(line)
                received = self.ms()
            path = f"clip-{len(self.log):03}.mp4"
            (self.folder / path).write_bytes(movie)
            self.log.append(
                {
                    "clip": path,
                    "first": clip[0].seq,
                    "last": previous,
                    "timestamps_ms": [self.ms(f.at) for f in clip],
                    "sent_ms": sent,
                    "received_ms": received,
                    "samples_during_inference": self.seq - sent_seq,
                    "answer": reply["text"],
                    "tokens": reply["tokens"],
                }
            )

    async def decision(self, image, since, index):
        # End with the exact frame protected by the action's MCP frame_id.
        # Include a pair of earlier samples of this window when available.
        final = Image.open(io.BytesIO(base64.b64decode(image))).convert("RGB")
        earlier = [f for f in self.frames if since <= f.at]
        if len(earlier) >= 2:
            frames = [earlier[max(0, len(earlier) - 5)].image, earlier[-1].image]
        else:
            frames = [earlier[0].image, final] if earlier else [final, final]
        data = await asyncio.to_thread(encode, [*frames, final, final], 1024)
        (self.folder / f"decision-{index:02}.mp4").write_bytes(data)
        return base64.b64encode(data).decode()

    def report(self):
        for entry in self.log:
            entry["action_overlap_ms"] = sum(
                max(0, min(end, entry["received_ms"]) - max(begin, entry["sent_ms"]))
                for begin, end in self.actions
            )
        return {
            "skipped": self.skipped,
            "overlap_ms": sum(e["action_overlap_ms"] for e in self.log),
            "requests_completed": len(self.log),
            "samples": self.seq,
            "elapsed_ms": self.ms(),
            "capture_fps": FPS,
            "window": WINDOW,
            "encoding_fps": 2,
            "actions": self.actions,
            "clips": self.log,
        }


@asynccontextmanager
async def streaming(folder, prompt=OBSERVE, grammar=LABELS, bridge=None):
    stream = Stream(folder, prompt, grammar)
    session = connection() if bridge is None else nullcontext(bridge)
    async with session as bw, asyncio.TaskGroup() as group:
        capture = group.create_task(stream.capture())
        watch = group.create_task(stream.watch(bw))
        try:
            await stream.wait_after(1)
            yield stream
        finally:
            capture.cancel()
            watch.cancel()
            (folder / "video.json").write_text(json.dumps(stream.report(), indent=2))
