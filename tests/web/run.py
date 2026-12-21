import asyncio
import base64
import io
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from freefall_trial import trial
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from pages import page
from PIL import Image
from web_agent import run

task, seed, engine, port = sys.argv[1:]
folder = Path(os.environ["RUN"])
public = task == "selenium"
if public:
    goal = "Type Cedar into Text input and Maple into Textarea. Leave the form open. Do not press any button or Enter. Once both fields are filled, output done."
    expected = ["Cedar", "Maple"]
    title = "Web form"
else:
    goal, expected, html = page(task, int(seed))
    title = "DesktopPilot Web"
events = []
result = {
    "task": task,
    "seed": seed,
    "engine": engine,
    "goal": goal,
    "expected": expected,
    "events": events,
    "steps": [],
    "verified": False,
}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/":
            return self.send_error(404)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; form-action 'none'",
        )
        self.end_headers()
        self.wfile.write(html)

    def do_POST(self):
        if self.path != "/submit" or self.headers.get("Origin") != url:
            return self.send_error(400)
        data = json.loads(
            self.rfile.read(min(4096, int(self.headers["Content-Length"])))
        )
        events.append({"data": data, "ms": round((time.monotonic() - start) * 1000)})
        self.send_response(204)
        self.end_headers()


class Browser:
    def __init__(self, session):
        self.session = session

    async def call_tool(self, tool, args):
        if public:
            # Only the two text areas on this fixed 1024x768 demo page.
            if tool == "act":
                for click in args["clicks"]:
                    x, y = click["x"], click["y"]
                    if not (50 < x < 330 and (89 < y < 120 or 231 < y < 307)):
                        raise ValueError("outside allowed text fields")
            elif tool != "observe" and not (
                tool == "office_input"
                and args["kind"] == "type"
                and args["value"] in expected
            ):
                raise ValueError("only synthetic text allowed")
        if tool == "act":
            args = dict(args, stable_ms=60)
        return await self.session.call_tool(tool, args)


async def test():
    global start
    for _ in range(100):
        found = await asyncio.to_thread(
            subprocess.run,
            ["xdotool", "search", "--onlyvisible", "--name", f"^{title}$"],
            check=False,
            capture_output=True,
            text=True,
        )
        if found.returncode == 0:
            break
        await asyncio.sleep(0.05)
    wid = found.stdout.strip()
    await asyncio.to_thread(
        subprocess.run,
        ["xdotool", "windowsize", "--sync", wid, "1024", "768"],
        check=True,
        timeout=3,
    )
    await asyncio.sleep(0.45)
    params = StdioServerParameters(
        command=os.environ["PILOT"],
        args=["--mcp-web", wid] + (["--selenium"] if public else []),
        env={
            **{
                k: os.environ[k]
                for k in ("DISPLAY", "XAUTHORITY", "DESKTOP_PILOT_XVFB")
            },
            "DESKTOP_PILOT_FAST_OFFICE": "1",
        },
    )
    async with stdio_client(params) as (r, w), ClientSession(r, w) as s:
        await s.initialize()
        async with asyncio.timeout(20):
            while True:
                screenshot = await s.call_tool("observe", {})
                im = Image.open(
                    io.BytesIO(base64.b64decode(screenshot.content[1].data))
                )
                if (
                    im.size == (1024, 768)
                    and sum(im.convert("L").histogram()[:140]) > 1500
                ):
                    break
                await asyncio.sleep(0.15)
        rec = await asyncio.to_thread(
            subprocess.Popen,
            [
                "ffmpeg",
                "-loglevel",
                "error",
                "-f",
                "x11grab",
                "-video_size",
                "1024x768",
                "-framerate",
                "20",
                "-i",
                os.environ["DISPLAY"],
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-preset",
                "veryfast",
                "-pix_fmt",
                "yuv420p",
                str(folder / "web.mp4"),
            ],
            stdin=subprocess.PIPE,
        )
        try:
            await s.call_tool("observe", {})
            await asyncio.sleep(0.3)
            start = time.monotonic()
            async with asyncio.timeout(75):
                await (trial if engine == "ff" else run)(
                    Browser(s), goal, folder, result, int(port)
                )
            result["elapsed_ms"] = round((time.monotonic() - start) * 1000)
        finally:
            await asyncio.sleep(0.5)
            await asyncio.to_thread(rec.communicate, b"q", timeout=8)
            if public:
                frame = await s.call_tool("observe", {})
                png = base64.b64decode(frame.content[1].data)
                (folder / "final.png").write_bytes(png)
                im = Image.open(io.BytesIO(png))
                texts = []
                for box in [(51, 89, 330, 119), (51, 230, 330, 261)]:
                    b = io.BytesIO()
                    im.crop(box).resize((558, 62)).save(b, format="PNG")
                    texts.append(
                        (
                            await asyncio.to_thread(
                                subprocess.check_output,
                                ["tesseract", "stdin", "stdout", "--psm", "7"],
                                input=b.getvalue(),
                            )
                        )
                        .decode()
                        .strip()
                    )
                result["ocr"] = texts


with (
    ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
    tempfile.TemporaryDirectory() as profile,
):
    url = f"http://127.0.0.1:{server.server_port}"
    if public:
        url = "https://www.selenium.dev/selenium/web/web-form.html"
    else:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    chrome = subprocess.Popen(
        [
            "google-chrome",
            "--user-data-dir=" + profile,
            "--app=" + url,
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-sync",
            "--window-size=1024,768",
            "--window-position=0,0",
        ],
        start_new_session=True,
        stderr=subprocess.DEVNULL,
    )
    try:
        asyncio.run(test())
    finally:
        os.killpg(chrome.pid, signal.SIGTERM)
        chrome.wait(timeout=6)
        if public:
            result["verified"] = result.get("ocr") == expected
        else:
            server.shutdown()
            result["verified"] = [e["data"] for e in events] == [expected]
        (folder / "result.json").write_text(json.dumps(result, indent=2))
        print(result)
