"""One ordered session. Only an explicit --live server may return window pixels."""

import asyncio
import json
import time

from hybrid import HybridDecoder


class LiveBridge:
    def __init__(self, bridge, capture):
        self.bridge = bridge
        self.capture = capture

    @property
    def core(self):
        return self.bridge.core

    def _switch(self, xid):
        from window_delta import WindowCapture

        if xid != self.capture.xid:
            replacement = WindowCapture(xid)
            old, self.capture = self.capture, replacement
            old.close()

    def observe(self, base):
        return self.handle({"op": "live", "base": base})

    def handle(self, req):
        try:
            op = req.get("op")
            if op in ("list_windows", "select_window", "focus_window"):
                return self.bridge.window_request(req, self._switch)
            if op not in ("live", "invoke", "set_text"):
                raise ValueError("invalid_action")
            data, _ = self.bridge.snapshot()
            image = (
                self.capture.grab() if op == "live" else self.capture.grab(force=True)
            )
            after, nodes = self.bridge.snapshot()
            result = self.core.process(
                req,
                image,
                state=data,
                after=after,
                reads=self.capture.reads,
                damage=self.capture.damage_enabled,
            )
            if op == "live":
                return result
            return self.bridge.execute(result, nodes)
        except BaseException:
            self.core.reset()
            raise


class Remote:
    def __init__(self, reader, writer):
        self.reader, self.writer = reader, writer
        self.decoder = HybridDecoder()
        self.codecs = []
        self.preview = False
        self.state = None
        self.lock = asyncio.Lock()

    @classmethod
    async def connect(cls, path):
        return cls(*await asyncio.open_unix_connection(str(path), limit=32 * 1024**2))

    async def exchange(self, request):
        start = time.monotonic()
        try:
            async with asyncio.timeout(8):
                payload = json.dumps(request, separators=(",", ":")).encode() + b"\n"
                self.writer.write(payload)
                await self.writer.drain()
                line = await self.reader.readline()
                if not line:
                    raise ConnectionError("live session closed")
                reply = json.loads(line)
        except BaseException:
            self.writer.close()
            raise
        return reply, {
            "ms": round((time.monotonic() - start) * 1000, 2),
            "bytes": len(line),
            "request": len(payload),
        }

    async def observe(self):
        async with self.lock:
            for attempt in range(3):
                reply, stats = await self.exchange(
                    {
                        "op": "live",
                        "base": self.decoder.seq,
                        **({"codecs": self.codecs} if self.codecs else {}),
                    }
                )
                if not reply["ok"]:
                    if reply["error"] in (
                        "unstable_window",
                        "window_moved",
                        "window_unavailable",
                    ):
                        await asyncio.sleep(0.04)
                        continue
                    raise RuntimeError(reply["error"])
                packet = reply["video"]
                try:
                    image = self.decoder.apply(packet)
                except ValueError:
                    self.decoder = HybridDecoder()
                    self.codecs = []
                    self.state = None
                    if attempt == 2:
                        raise
                    continue
                if "controls" in reply:
                    self.state = {
                        "controls": reply["controls"],
                        "window": reply["window"],
                    }
                if not self.state:
                    raise ValueError("missing controls")
                self.state = {**self.state, "frame": reply["frame"]}
                self.preview = bool(reply.get("preview")) or packet["kind"] in (
                    "h264",
                    "hevc",
                )
                stats.update(
                    lossless=not self.preview,
                    kind=packet["kind"],
                    seq=packet["seq"],
                    metadata="controls" in reply,
                    reads=reply["reads"],
                    damage=reply["damage"],
                    video_bytes=len(json.dumps(packet, separators=(",", ":"))),
                )
                return image, self.state, stats
            raise RuntimeError("unstable window")

    async def act(self, frame, action):
        async with self.lock:
            if self.preview:
                return {"ok": False, "error": "preview_only"}
            if action["op"] not in ("invoke", "set_text"):
                raise ValueError("invalid action")
            reply, _ = await self.exchange(
                {
                    "frame": frame,
                    "op": action["op"],
                    "id": action["id"],
                    "value": action.get("value"),
                }
            )
            return reply
