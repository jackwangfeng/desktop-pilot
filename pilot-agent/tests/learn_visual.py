"""Chrome renders real PNG frames. A private test CLI forwards only guarded mouse clicks."""

import argparse
import asyncio
import json
import shutil
import tempfile
from pathlib import Path

from chrome import chrome
from learn_chrome import page

BRIDGE = """#!/usr/bin/env python3
import socket,sys
from pathlib import Path
with socket.socket(socket.AF_UNIX) as s:
    s.connect(str(Path(__file__).with_name('lab.sock')))
    f=s.makefile('rb')
    for line in sys.stdin.buffer:
        if line.strip()==b'quit': break
        s.sendall(line)
        sys.stdout.buffer.write(f.readline())
        sys.stdout.buffer.flush()
"""


async def serve(reader, writer, read, cdp, url):
    frame = 0
    try:
        while line := await reader.readline():
            assert await read("location.href") == url
            req = json.loads(line)
            if req == {"op": "observe", "image": True}:
                frame += 1
                data = await cdp("Page.captureScreenshot", format="png")
                w, h = await read("[innerWidth,innerHeight]")
                reply = {
                    "ok": True,
                    "scope": "desktop",
                    "width": w,
                    "height": h,
                    "frame": str(frame),
                    "png_base64": data["data"],
                }
            else:
                assert req["op"] == "click" and req["frame"] == str(frame)
                x, y = req["x"], req["y"]
                assert 120 <= x < 860 and 150 <= y < 380
                for kind in ("mousePressed", "mouseReleased"):
                    await cdp(
                        "Input.dispatchMouseEvent",
                        type=kind,
                        x=x,
                        y=y,
                        button="left",
                        clickCount=1,
                    )
                reply = {"ok": True}
            writer.write(json.dumps(reply).encode() + b"\n")
            await writer.drain()
    finally:
        writer.close()


async def exercise(folder, port):
    web = await asyncio.start_server(page, "127.0.0.1", 0)
    url = f"http://127.0.0.1:{web.sockets[0].getsockname()[1]}/"
    async with (
        web,
        chrome(
            url, extra_args=("--password-store=basic", "--force-device-scale-factor=1")
        ) as (read, cdp),
    ):
        await read("""(()=>{
        document.body.style.margin='0';
        document.body.innerHTML='<canvas width="940" height="480"></canvas>';
        const canvas=document.querySelector('canvas'),ctx=canvas.getContext('2d');
        window.clicks=[];
        window.draw=(x,color,duplicate,wrong)=>{
          ctx.fillStyle='#fff';ctx.fillRect(0,0,940,480);
          ctx.fillStyle=wrong?'orange':'#12624e';ctx.fillRect(20,20,80,80);
          ctx.fillStyle='white';ctx.font='bold 28px sans-serif';ctx.textAlign='center';ctx.fillText('DP',60,70);
          for(const p of (duplicate?[x,760]:[x])){
            ctx.fillStyle=color;ctx.fillRect(p-80,190,160,60);
            ctx.fillStyle='white';ctx.fillText('Preview',p,230);
          }
          canvas.onclick=(e)=>{
            clicks.push([e.clientX,e.clientY]);
            if(Math.abs(e.clientX-x)<80 && Math.abs(e.clientY-220)<30){
              ctx.fillStyle='#00ff00';ctx.fillRect(25,400,70,50);
            }
          }
        };
        })()""")
        agent = folder / "pilot-agent"
        shutil.copy("target/release/pilot-agent", agent)
        bridge = folder / "pilot-cli"
        bridge.write_text(BRIDGE)
        bridge.chmod(0o700)
        task = folder / "task.json"
        model = folder / "provider.json"
        values = folder / "values.json"
        values.write_text("{}")
        task.write_text(
            json.dumps(
                {
                    "goal": "Click once on the center of the word Preview on the colored button.",
                    "allow": {"click_rect": [120, 150, 740, 230]},
                    "expect": {"x": 50, "y": 420, "rgb": [0, 255, 0]},
                }
            )
        )
        async with await asyncio.start_unix_server(
            lambda r, w: serve(r, w, read, cdp, url), folder / "lab.sock"
        ):
            for i, (x, expected) in enumerate(
                [
                    (230, "learn"),
                    (375, "replay"),
                    (450, "ambiguous_visual_target"),
                    (510, "repair"),
                    (290, "replay"),
                    (390, "skill_anchor_changed"),
                ]
            ):
                await read(
                    f"draw({x},'{('#12624e' if i < 3 else '#983200')}',{int(i == 2)},{int(i == 5)})"
                )
                if expected in ("learn", "repair"):
                    model.write_text(
                        json.dumps(
                            {
                                "provider": "openai",
                                "model": "coder390",
                                "normalized_clicks": True,
                                "port": port,
                            }
                            if port
                            else {
                                "provider": "replay",
                                "actions": [{"op": "click", "x": x, "y": 220}],
                            }
                        )
                    )
                else:
                    model.unlink(missing_ok=True)
                before = await read("clicks.length")
                anchor = ["--visual-anchor", "60", "60"] if i == 0 else []
                child = await asyncio.create_subprocess_exec(
                    agent,
                    task,
                    model,
                    "--skills",
                    folder / "library",
                    values,
                    *anchor,
                    "--repair",
                    "--write",
                    "--images",
                    "--desktop",
                    stdout=asyncio.subprocess.PIPE,
                )
                data, _ = await asyncio.wait_for(child.communicate(), 20)
                print(i, data.decode().strip(), flush=True)
                result = json.loads(data)
                assert (
                    result["skill_mode"] if result["ok"] else result["error"]
                ) == expected
                clicks = await read(f"clicks.slice({before})")
                if expected in ("learn", "repair"):
                    assert len(clicks) == 1
                    offset = clicks[0][0] - x, clicks[0][1] - 220
                    assert abs(offset[0]) < 80 and abs(offset[1]) < 30
                assert clicks == (
                    [[x + offset[0], 220 + offset[1]]] if result["ok"] else []
                )
                assert len(list((folder / "library").glob("*.json"))) == (
                    1 if i < 3 else 2
                )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int)
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(exercise(Path(tmp), parser.parse_args().port))
