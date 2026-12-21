import argparse
import asyncio
import json
import os
import signal
import zipfile
from pathlib import Path
from urllib.parse import urlsplit
from xml.etree import ElementTree

from chrome import chrome
from journey import HOME, lookup, save
from sites import shell

folder = Path(os.environ["RUN"])
report = folder / "Report.odt"


async def run(args, trace, procs):
    async with chrome(HOME) as (read, _):
        value = await lookup(read, args.port, args.module, trace)
    if (
        urlsplit(trace[-1]["url"]).path != f"/3/library/{args.module}.html"
        or value != f"Lib/{args.module}.py"
    ):
        raise ValueError("wrong module or source")
    draft = report.with_suffix(".rtf")
    draft.write_text(r"{\rtf1\ansi\fs40 Draft}")
    proc = await asyncio.create_subprocess_exec(
        "libreoffice",
        "-env:UserInstallation=" + (folder / "convert").as_uri(),
        "--headless",
        "--convert-to",
        "odt",
        str(draft),
        cwd=folder,
    )
    if await proc.wait() or not report.exists():
        raise RuntimeError("conversion failed")
    ids = []
    for name, path in [("Calc", "--calc"), ("Writer", str(report))]:
        procs.append(
            await asyncio.create_subprocess_exec(
                "libreoffice",
                "-env:UserInstallation=" + (folder / name).as_uri(),
                "--nologo",
                "--norestore",
                "--nofirststartwizard",
                path,
                start_new_session=True,
            )
        )
        wid = (
            await shell(
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--class",
                "libreoffice-" + name.lower(),
            )
        ).splitlines()[0]
        await asyncio.sleep(0.8)
        if name == "Writer" and report.name not in await shell(
            "xdotool", "getwindowname", wid
        ):
            raise ValueError("wrong report")
        await shell(
            "xprop",
            "-id",
            wid,
            "-f",
            "_NET_WM_NAME",
            "8u",
            "-set",
            "_NET_WM_NAME",
            "DesktopPilot " + name,
        )
        ids.append(wid)

    async def interrupt():
        await shell("xdotool", "windowfocus", "--sync", ids[0])

    await save(*ids, value, trace, interrupt if args.interrupt else None)
    if args.interrupt and not any(e.get("error") == "focus_lost" for e in trace):
        raise RuntimeError("interruption not detected")
    async with asyncio.timeout(6):
        while True:
            await asyncio.sleep(0.3)
            with zipfile.ZipFile(report) as doc:
                body = ElementTree.fromstring(doc.read("content.xml")).find(
                    ".//{*}body"
                )
                if "".join(body.itertext()).strip() == value:
                    return


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("port", type=int)
    p.add_argument("module")
    p.add_argument("--interrupt", action="store_true")
    trace = []
    procs = []
    result = {"trace": trace, "verified": False}
    try:
        await run(p.parse_args(), trace, procs)
        result["verified"] = True
    finally:
        (folder / "result.json").write_text(json.dumps(result, indent=2))
        for proc in procs:
            if proc.returncode is None:
                os.killpg(proc.pid, signal.SIGTERM)
        await asyncio.gather(*(proc.wait() for proc in procs))


asyncio.run(main())
