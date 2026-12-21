"""Verify a Mac-generated scroll recording with the actual preview decoder."""

import hashlib
import json
import sys
from pathlib import Path

from hybrid import HybridDecoder


def check(lines, out):
    decoder = HybridDecoder()
    rows = []
    for line in lines:
        row = json.loads(line)
        packet = row["packet"]
        kind = packet["kind"]
        image = decoder.apply(packet)
        exact = hashlib.sha256(image.tobytes()).hexdigest() == row["reference"]
        if kind not in ("h264", "hevc") and not exact:
            raise ValueError("incorrect lossless frame")
        phase = row["phase"]
        if phase in ("idle", "typing", "blink", "still", "video_still") and not exact:
            raise ValueError("lossy text")
        if phase == "scroll" and kind == "h264":
            image.save(out / "scrolling.png")
        if phase == "blink" and kind == "full":
            image.save(out / "restored.png")
        rows.append(
            {
                "phase": phase,
                "seq": decoder.seq,
                "kind": kind,
                "exact": exact,
                "bytes": len(json.dumps(packet, separators=(",", ":"))),
                "full": row["fullBytes"],
            }
        )
    expected = (
        ["full", "same", "same"]
        + ["patch"] * 4
        + ["h264"] * 11
        + ["full", "patch", "patch"]
        + ["same"] * 3
        + ["full"]
        + ["hevc"] * 9
        + ["full", "same"]
    )
    if [x["kind"] for x in rows] != expected:
        raise ValueError("unexpected switching")
    (out / "results.json").write_text(json.dumps(rows, indent=2))
    print(
        "36 frames verified",
        sum(x["bytes"] for x in rows),
        sum(x["full"] for x in rows),
    )


if __name__ == "__main__":
    check(sys.stdin, Path(sys.argv[1]))
