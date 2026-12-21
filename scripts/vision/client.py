import asyncio
import json
from contextlib import asynccontextmanager

from bw_live import pack, thumbnail
from video_stream import Stream

QUESTION = "Look only at the LAST screenshot. Which app is visible now? A: Calc spreadsheet with grid. B: Writer word processor with white paper. C: neither."


def command(name):
    if name not in ("joy", "mini", "joyact"):
        raise ValueError(name)
    return [
        "ssh",
        "-T",
        "-oBatchMode=yes",
        "-oConnectTimeout=5",
        "bw",
        f"nc -N -U ~/desktop-pilot-live/{name}.sock",
    ]


async def watch(stream, proc):
    seq = 0
    previous = None
    while True:
        await stream.wait_after(seq)
        frame = stream.frames[-1]
        seq = frame.seq
        im = await asyncio.to_thread(thumbnail, frame.image)
        if previous == im:
            continue
        previous = im
        msg = {"png": await asyncio.to_thread(pack, im), "question": QUESTION}
        proc.stdin.write(json.dumps(msg).encode() + b"\n")
        await proc.stdin.drain()
        line = await asyncio.wait_for(proc.stdout.readline(), 12)
        if not line:
            raise RuntimeError(
                "BW observer offline. Run scripts/vision/connect.sh with the model name."
            )
        reply = json.loads(line)
        at = stream.ms(frame.at)
        answer = {"A": "CALC", "B": "WRITER", "C": "OTHER"}[reply.pop("answer")]
        stream.log.append(
            dict(
                clip=f"kv-{seq}",
                last=seq,
                answer=answer,
                timestamps_ms=[at],
                age_ms=stream.ms() - at,
                **reply,
            )
        )
        print("BW", seq, answer, stream.log[-1]["age_ms"], "ms", flush=True)


@asynccontextmanager
async def streaming(folder, name):
    stream = Stream(folder, QUESTION, None)
    proc = await asyncio.create_subprocess_exec(
        *command(name), stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE
    )
    try:
        async with asyncio.TaskGroup() as g:
            tasks = [
                g.create_task(stream.capture()),
                g.create_task(watch(stream, proc)),
            ]
            try:
                await stream.wait_after(1)
                yield stream
            finally:
                for task in tasks:
                    task.cancel()
    finally:
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 2)
        except TimeoutError:
            proc.kill()
            await proc.wait()
        (folder / "observer.json").write_text(
            json.dumps(
                {"model": name, "samples": stream.seq, "events": stream.log}, indent=2
            )
        )
