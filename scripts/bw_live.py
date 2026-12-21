"""Incremental frame uplink and asynchronous BW event receiver."""

import asyncio
import base64
import io
import json
from contextlib import asynccontextmanager, nullcontext

from bw_session import connection
from PIL import Image
from video_stream import LABELS, OBSERVE, Stream


def thumbnail(image):
    return image.resize((384, 288), Image.Resampling.BILINEAR)


def pack(image):
    buf = io.BytesIO()
    image.save(buf, format="PNG", compress_level=2)
    return base64.b64encode(buf.getvalue()).decode()


class Live(Stream):
    def __init__(self, folder, prompt, grammar, bw):
        super().__init__(folder, prompt, grammar)
        self.bw = bw
        self.pending = None
        self.uploaded = 0
        self.ticks = 0
        self.wire_bytes = 0
        self.decisions = []

    async def send(self, msg):
        packet = json.dumps(msg, separators=(",", ":")).encode() + b"\n"
        self.wire_bytes += len(packet)
        self.bw.stdin.write(packet)
        await self.bw.stdin.drain()

    async def upload(self):
        previous = None
        seq = 0
        while True:
            await self.wait_after(seq + 1)
            frame = self.frames[-1]
            seq = frame.seq
            image = await asyncio.to_thread(thumbnail, frame.image)
            msg = {"op": "frame", "seq": seq, "at": self.ms(frame.at)}
            if image != previous:
                previous = image
                msg["png"] = await asyncio.to_thread(pack, image)
                self.uploaded += 1
            await self.send(msg)
            self.ticks += 1

    async def ask(self, index, png, prompt, grammar):
        future = asyncio.get_running_loop().create_future()
        self.pending = (index, future)
        try:
            await self.send(
                {
                    "op": "ask",
                    "id": index,
                    "png": png,
                    "prompt": prompt,
                    "grammar": grammar,
                }
            )
            return await asyncio.wait_for(future, 15)
        finally:
            self.pending = None

    async def receive(self):
        while line := await self.bw.stdout.readline():
            msg = json.loads(line)
            now = self.ms()
            if msg["op"] == "event":
                msg["age_ms"] = now - msg["timestamps_ms"][-1]
                msg["answer"] = msg.pop("text")
                msg["clip"] = f"event-{msg['last']}"
                self.log.append(msg)
                print("BW", msg["last"], msg["answer"], msg["age_ms"], "ms", flush=True)
            elif (
                msg["op"] == "result" and self.pending and msg["id"] == self.pending[0]
            ):
                self.decisions.append(
                    {k: msg[k] for k in ("id", "start", "end", "tokens")}
                )
                if not self.pending[1].done():
                    self.pending[1].set_result(line)
            else:
                raise RuntimeError("unexpected BW message")
        raise RuntimeError("BW live session disconnected")

    def report(self):
        return {
            "samples": self.seq,
            "elapsed_ms": self.ms(),
            "ticks": self.ticks,
            "uploaded": self.uploaded,
            "repeats": self.ticks - self.uploaded,
            "uplink_bytes": self.wire_bytes,
            "events": self.log,
            "decisions": self.decisions,
        }


@asynccontextmanager
async def streaming(folder, prompt=OBSERVE, grammar=LABELS, bridge=None):
    session = connection(True) if bridge is None else nullcontext(bridge)
    async with session as bw:
        stream = Live(folder, prompt, grammar, bw)
        await stream.send({"op": "start", "prompt": prompt, "grammar": grammar})
        hello = await asyncio.wait_for(bw.stdout.readline(), 8)
        if not hello or json.loads(hello).get("op") != "ready":
            raise RuntimeError("BW service unavailable")
        async with asyncio.TaskGroup() as group:
            tasks = [
                group.create_task(f())
                for f in (stream.capture, stream.upload, stream.receive)
            ]
            try:
                await stream.wait_after(1)
                yield stream
            finally:
                for task in tasks:
                    task.cancel()
                (folder / "live.json").write_text(json.dumps(stream.report(), indent=2))
