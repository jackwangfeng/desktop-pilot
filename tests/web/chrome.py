import asyncio
import json
import os
import signal
import subprocess
import tempfile
from contextlib import asynccontextmanager
from pathlib import Path

import httpx
import websockets


@asynccontextmanager
async def chrome(url, *, extra_args=()):
    with tempfile.TemporaryDirectory() as profile:
        proc = await asyncio.create_subprocess_exec(
            "google-chrome",
            *extra_args,
            "--user-data-dir=" + profile,
            "--remote-debugging-port=0",
            "--app=" + url,
            "--disable-sync",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--window-size=1024,768",
            "--window-position=0,0",
            start_new_session=True,
            stderr=subprocess.DEVNULL,
        )
        try:
            async with (
                asyncio.timeout(20),
                httpx.AsyncClient(trust_env=False) as client,
            ):
                while not (f := Path(profile, "DevToolsActivePort")).exists():
                    await asyncio.sleep(0.1)
                port = f.read_text().splitlines()[0]
                while True:
                    pages = (
                        await client.get(f"http://127.0.0.1:{port}/json/list")
                    ).json()
                    tab = next(
                        (
                            t
                            for t in pages
                            if t["type"] == "page"
                            and (
                                t["url"].startswith("https://")
                                or t["url"] == url
                                and url.startswith("http://127.0.0.1:")
                            )
                        ),
                        None,
                    )
                    if tab:
                        break
                    await asyncio.sleep(0.15)
            async with websockets.connect(
                tab["webSocketDebuggerUrl"], max_size=8000000
            ) as ws:
                n = 0

                async def call(method, **params):
                    nonlocal n
                    n += 1
                    await ws.send(
                        json.dumps({"id": n, "method": method, "params": params})
                    )
                    async with asyncio.timeout(8):
                        while True:
                            msg = json.loads(await ws.recv())
                            if msg.get("id") == n:
                                if "error" in msg:
                                    raise RuntimeError(msg["error"])
                                return msg["result"]

                async def read(expr):
                    data = await call(
                        "Runtime.evaluate", expression=expr, returnByValue=True
                    )
                    if "exceptionDetails" in data:
                        raise ValueError(data["exceptionDetails"]["text"])
                    return data["result"].get("value")

                async with asyncio.timeout(22):
                    while not await read(
                        "document.body && document.readyState!=='loading' && document.title && document.body.innerText.length>3"
                    ):
                        await asyncio.sleep(0.25)
                await asyncio.sleep(1.6)
                yield read, call
        finally:
            if proc.returncode is None:
                os.killpg(proc.pid, signal.SIGTERM)
                await asyncio.wait_for(proc.wait(), 6)
