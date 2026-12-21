"""Shared local and remote H.264 transport."""

import subprocess

from PIL import Image


def encode(frames, width):
    # The BW decoder subsamples higher frame rates. Preserve visual order at
    # 2 fps in the transport, keeping real capture timestamps outside the MP4.
    height = width * 3 // 4
    data = b"".join(
        (
            im
            if im.size == (width, height)
            else im.resize((width, height), Image.Resampling.BILINEAR)
        ).tobytes()
        for im in frames
    )
    cmd = [
        "ffmpeg",
        "-nostdin",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        f"{width}x{height}",
        "-r",
        "2",
        "-i",
        "pipe:0",
        "-an",
        "-c:v",
        "libx264",
        "-threads",
        "2",
        "-preset",
        "ultrafast",
        "-crf",
        "15",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "frag_keyframe+empty_moov",
        "-f",
        "mp4",
        "pipe:1",
    ]
    return subprocess.run(
        cmd, input=data, stdout=subprocess.PIPE, check=True, timeout=4
    ).stdout
