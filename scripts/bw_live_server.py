"""BW real-time vision session. The transport is a private SSH stdio channel."""

import asyncio
import base64
import io
import json
import sys
from collections import deque
from time import monotonic

from PIL import Image
from video_codec import encode

from bw_bridge import infer


def emit(**data):
    print(json.dumps(data, separators=(",", ":")), flush=True)


def decode(png):
    with Image.open(
        io.BytesIO(base64.b64decode(png, validate=True)), formats=["PNG"]
    ) as img:
        if img.size != (384, 288):
            raise ValueError("expected 384x288")
        return img.convert("RGB")


class Vision:
    def __init__(self, prompt, grammar):
        self.prompt = prompt
        self.grammar = grammar
        self.frames = deque(maxlen=12)
        self.pending = None
        self.dirty = False
        self.last = 0
        self.wake = asyncio.Event()
        self.started = monotonic()

    def ms(self):
        return round(1000 * (monotonic() - self.started))

    def receive(self, msg):
        if msg["op"] == "ask":
            if self.pending is not None:
                raise ValueError("only one pending decision allowed")
            self.pending = msg
        elif msg["op"] == "frame":
            seq = msg["seq"]
            at = msg["at"]
            if self.frames and (seq <= self.frames[-1][0] or at < self.frames[-1][1]):
                raise ValueError("unordered frames")
            if "png" in msg:
                image = decode(msg["png"])
                self.change = at
                self.dirty = True
            elif self.frames:
                image = self.frames[-1][2]
            else:
                raise ValueError("missing initial image")
            while self.frames and at - self.frames[0][1] > 2000:
                self.frames.popleft()
            self.frames.append((seq, at, image))
        else:
            raise ValueError("unexpected operation")
        self.wake.set()

    async def work(self):
        # One worker owns the HTTP connection. Camera ingestion never waits for inference.
        while True:
            await self.wake.wait()
            self.wake.clear()
            if self.pending:
                msg, self.pending = self.pending, None
                self.wake.set()
                start = self.ms()
                reply = await asyncio.to_thread(
                    infer,
                    {
                        "model": "coder390",
                        "prompt": msg["prompt"],
                        "grammar": msg.get("grammar"),
                        "png": msg["png"],
                    },
                )
                emit(op="result", id=msg["id"], start=start, end=self.ms(), **reply)
                continue
            if (
                len(self.frames) < 4
                or not self.dirty
                or self.frames[-1][1] - self.last < 460
            ):
                continue
            # Let a change reach both halves of a video frame pair.
            if (
                self.frames[-1][1] - self.change < 250
                and self.frames[-1][1] - self.last < 1100
            ):
                continue
            clip = list(self.frames)
            if len(clip) % 2:
                clip = clip[1:]
            self.dirty = False
            self.last = clip[-1][1]
            start = self.ms()
            movie = await asyncio.to_thread(encode, [f[2] for f in clip], 384)
            if self.pending:
                self.dirty = True
                continue
            reply = await asyncio.to_thread(
                infer,
                {
                    "model": "coder390",
                    "video": base64.b64encode(movie).decode(),
                    "prompt": self.prompt,
                    "grammar": self.grammar,
                    "max_tokens": 32,
                },
            )
            emit(
                op="event",
                first=clip[0][0],
                last=clip[-1][0],
                timestamps_ms=[f[1] for f in clip],
                newest=self.frames[-1][0],
                video_bytes=len(movie),
                start=start,
                end=self.ms(),
                **reply,
            )


async def serve():
    reader = asyncio.StreamReader(limit=5 * 1024 * 1024)
    await asyncio.get_running_loop().connect_read_pipe(
        lambda: asyncio.StreamReaderProtocol(reader), sys.stdin.buffer
    )
    hello = json.loads(await asyncio.wait_for(reader.readline(), 10))
    if hello["op"] != "start":
        raise ValueError("expected start")
    service = Vision(hello["prompt"], hello.get("grammar"))
    emit(op="ready", model="coder390", version=1)

    async def ingest():
        while line := await asyncio.wait_for(reader.readline(), 30):
            msg = json.loads(line)
            if msg["op"] == "stop":
                return
            service.receive(msg)

    tasks = [asyncio.create_task(ingest()), asyncio.create_task(service.work())]
    done, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    for task in pending:
        task.cancel()
    await asyncio.gather(*pending, return_exceptions=True)
    for task in done:
        task.result()


if __name__ == "__main__":
    asyncio.run(serve())
