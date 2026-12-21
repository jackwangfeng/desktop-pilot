"""Audit local video evidence without sending it to BW."""

import itertools
import json
import subprocess
import sys
from pathlib import Path


def inspect_clip(path, count):
    raw = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,nb_read_frames",
            "-of",
            "json",
            str(path),
        ]
    )
    stream = json.loads(raw)["streams"][0]
    if stream["codec_name"] != "h264" or int(stream["nb_read_frames"]) != count:
        raise ValueError(f"invalid clip {path}")


def audit(folder):
    data = json.loads((folder / "video.json").read_text())
    clips = data["clips"]
    if len(clips) < 2 or not all(
        a["last"] < b["last"] for a, b in itertools.pairwise(clips)
    ):
        raise ValueError("missing or stalled stream")
    timeline = []
    for clip in clips:
        inspect_clip(folder / clip["clip"], len(clip["timestamps_ms"]))
        timeline.append((clip["sent_ms"], clip["received_ms"]))
    if (folder / "temporal.json").exists():
        trials = json.loads((folder / "temporal.json").read_text())
        if (
            len(trials) != 2
            or trials[0]["actual"].split() != trials[1]["actual"].split()[::-1]
        ):
            raise ValueError("order check failed")
        for trial in trials:
            movie = folder / trial["clip"]
            pixels = subprocess.check_output(
                [
                    "ffmpeg",
                    "-v",
                    "error",
                    "-i",
                    str(movie),
                    "-pix_fmt",
                    "rgb24",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ]
            )
            if (
                max(pixels[-384 * 288 * 3 :]) > 5
                or trial["actual"] != trial["expected"]
            ):
                raise ValueError("last frame or order mismatch")
    else:
        result = json.loads((folder / "result.json").read_text())
        if result["verified"] is not True or not result["source_unchanged"]:
            raise ValueError("task not verified")
        for i, step in enumerate(result["steps"]):
            if step["media"] != "video/mp4":
                raise ValueError("non-video decision")
            inspect_clip(folder / f"decision-{i:02}.mp4", 4)
            timeline.append((step["sent_ms"], step["received_ms"]))
        overlap = sum(
            max(0, min(b, c["received_ms"]) - max(a, c["sent_ms"]))
            for a, b in data["actions"]
            for c in clips
        )
        if overlap <= 0 or overlap != data["overlap_ms"]:
            raise ValueError("no confirmed overlap")
    timeline.sort()
    if any(a[1] > b[0] for a, b in itertools.pairwise(timeline)):
        raise ValueError("concurrent requests")
    print(
        folder.name,
        data["samples"],
        "samples",
        len(clips),
        "observer clips",
        data["overlap_ms"],
        "ms overlap",
    )


if __name__ == "__main__":
    for arg in sys.argv[1:]:
        audit(Path(arg))
