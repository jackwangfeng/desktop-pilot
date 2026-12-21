import asyncio
import base64
import json
import os
import re
import sys
from pathlib import Path

import httpx
from desktop_agent import translate
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from remote_viewer import bind, viewer_args, window_title

folder = Path(os.environ["RUN"])


async def main():
    viewer = await asyncio.create_subprocess_exec(*viewer_args(folder / "vnc.sock"))
    try:
        async with asyncio.timeout(12):
            while True:
                search = await asyncio.create_subprocess_exec(
                    "xdotool",
                    "search",
                    "--onlyvisible",
                    "--name",
                    "DesktopPilotRemote",
                    stdout=asyncio.subprocess.PIPE,
                )
                output, _ = await search.communicate()
                if output.strip():
                    break
                await asyncio.sleep(0.1)
        wid = output.decode().splitlines()[0]
        await asyncio.sleep(0.9)
        title = await asyncio.to_thread(window_title, wid)
        params = StdioServerParameters(
            command=os.environ["PILOT"],
            args=await asyncio.to_thread(bind, wid, title),
            env={
                k: os.environ[k]
                for k in ["DISPLAY", "XAUTHORITY", "DESKTOP_PILOT_XVFB"]
            },
        )
        async with stdio_client(params) as (r, w), ClientSession(r, w) as s:
            await s.initialize()

            async def observe(name):
                frame = await s.call_tool("observe", {})
                if frame.isError:
                    raise RuntimeError(frame.content[0].text)
                (folder / (name + ".png")).write_bytes(
                    base64.b64decode(frame.content[1].data)
                )
                return frame

            frame = await observe("start")
            png = frame.content[1].data
            content = [
                {
                    "type": "image_url",
                    "image_url": {"url": "data:image/png;base64," + png},
                },
                {
                    "type": "text",
                    "text": "Read the ticket number on the remote panel. Give the center of the blank input, its six digit number, and the center of the Verify button in actual screenshot pixels (1024 x 768). Output only five space separated integers: inputX inputY number buttonX buttonY.",
                },
            ]
            async with httpx.AsyncClient(trust_env=False, timeout=15) as client:
                response = await client.post(
                    f"http://127.0.0.1:{int(sys.argv[1])}/v1/chat/completions",
                    json={
                        "model": "coder390",
                        "temperature": 0,
                        "max_tokens": 48,
                        "messages": [{"role": "user", "content": content}],
                        "chat_template_kwargs": {"enable_thinking": False},
                    },
                )
                response.raise_for_status()
                plan = response.json()["choices"][0]["message"]["content"].strip()
            print(title, plan)
            if not re.fullmatch(r"\d+ \d+ \d{6} \d+ \d+", plan):
                raise ValueError("bad plan")
            x, y, number, bx, by = plan.split()
            for i, action in enumerate(
                [
                    ["click", int(x), int(y)],
                    ["type", number],
                    ["click", int(bx), int(by)],
                ]
            ):
                frame = await s.call_tool(
                    *translate(action, frame.structuredContent["frame_id"])
                )
                if frame.isError:
                    raise RuntimeError(frame.content[0].text)
                await asyncio.sleep(0.25)
                frame = await observe(f"step{i}")
            success = (folder / "receipt").is_file() and (
                folder / "receipt"
            ).read_text() == number
            (folder / "result.json").write_text(
                json.dumps({"viewer": title, "plan": plan, "verified": success})
            )
            if not success:
                raise RuntimeError("no receipt")
    finally:
        if viewer.returncode is None:
            viewer.terminate()
            await viewer.wait()


asyncio.run(main())
