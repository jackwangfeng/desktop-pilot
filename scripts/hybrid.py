"""Negotiate hardware video only for interactive previews, never for MCP or AI."""

import base64

from window_delta import Decoder, checked_size

try:
    import av
except ImportError:
    av = None


class HybridDecoder:
    def __init__(self):
        self.lossless = Decoder()
        self.seq = None
        self.video = None
        self.name = None

    @staticmethod
    def available():
        if av is None:
            return []
        return [c for c in ("h264", "hevc") if c in av.codecs_available]

    def apply(self, packet):
        kind = packet["kind"]
        if kind not in ("h264", "hevc"):
            if self.video is not None and (kind != "full" or packet["seq"] <= self.seq):
                raise ValueError("need lossless refresh")
            image = self.lossless.apply(packet)
            self.seq = self.lossless.seq
            self.video = self.name = None
            return image
        if (
            kind not in self.available()
            or self.seq is None
            or packet["base"] != self.seq
            or packet["seq"] != self.seq + 1
        ):
            raise ValueError("invalid video reference")
        size = checked_size(*packet["size"])
        if packet["key"] is True:
            self.video = av.CodecContext.create(kind, "r")
            self.video.thread_count = 1
            self.name = kind
        if self.video is None or kind != self.name:
            raise ValueError("need keyframe")
        payload = base64.b64decode(packet["data"], validate=True)
        try:
            frames = self.video.decode(av.Packet(payload))
            if len(frames) != 1 or (frames[0].width, frames[0].height) != size:
                raise ValueError("unexpected video output")
            image = frames[0].to_image()
        except (ValueError, RuntimeError, av.error.FFmpegError) as exc:
            raise ValueError("video decode failed") from exc
        self.seq = packet["seq"]
        return image
