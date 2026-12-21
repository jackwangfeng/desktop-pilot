"""Same last screen, opposite histories. The model receives no answer key."""

import asyncio
import json
import os
import random
import subprocess
from pathlib import Path

if os.environ.get("BW_LIVE") == "1":
    from bw_live import streaming
else:
    from video_stream import streaming

folder = Path(os.environ["RUN"])
question = "Which two solid colors appeared in temporal order before the final black screen? Ignore black. Output just the two uppercase color names in order, separated by one space."
pattern = "(RED|BLUE|GREEN|YELLOW) (RED|BLUE|GREEN|YELLOW)"


async def main():
    pair = random.Random(int(os.environ.get("SEED", "17"))).sample(
        ["red", "blue", "green", "yellow"], 2
    )
    results = []
    async with asyncio.timeout(35), streaming(folder, question, pattern) as stream:

        async def show(color, count):
            await asyncio.to_thread(
                subprocess.run, ["xsetroot", "-solid", color], check=True
            )
            n = stream.seq
            await stream.wait_after(n + count - 1)

        for colors in [pair, pair[::-1]]:
            await show("black", 24)
            await show(colors[0], 8)
            await show(colors[1], 8)
            await show("black", 3)
            end = stream.seq
            while not stream.log or stream.log[-1]["last"] < end:
                await stream.wait_after(stream.seq)
            clip = stream.log[-1]
            expected = " ".join(colors).upper()
            actual = clip["answer"].strip()
            if stream.frames[-1].image.getextrema() != ((0, 0),) * 3:
                raise RuntimeError("final frame not black")
            results.append(
                {
                    "expected": expected,
                    "actual": actual,
                    "clip": clip["clip"],
                    "correct": actual == expected,
                }
            )
            print(results[-1], flush=True)
    (folder / "temporal.json").write_text(json.dumps(results, indent=2))
    if not all(r["correct"] for r in results):
        raise RuntimeError("incorrect temporal order")


asyncio.run(main())
