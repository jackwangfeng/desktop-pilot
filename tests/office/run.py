"""End-to-end tests. The controller only receives a text goal and screenshots."""

import argparse
import asyncio
import json
import os
import random
import shutil
import signal
import subprocess as sp
import time
from contextlib import asynccontextmanager, suppress
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZipFile

from desktop_agent import run
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from openpyxl import Workbook
from openpyxl.styles import Font
from verify_sheet import sheet_matches

folder = Path(os.environ["RUN"])
p = argparse.ArgumentParser()
p.add_argument("--seed", type=int, default=42)
p.add_argument("--reverse", action="store_true")
modes = p.add_mutually_exclusive_group()
modes.add_argument("--joy-stream", action="store_true")
modes.add_argument("--stream-actions", action="store_true")
p.add_argument("--fast-office", action="store_true")
modes.add_argument("--freefall", type=int, metavar="LOCAL_PORT")
modes.add_argument("--direct-still", action="store_true")
modes.add_argument("--direct", action="store_true")
modes.add_argument("--observer", choices=["joy", "mini"])
modes.add_argument("--live", action="store_true")
modes.add_argument("--video", action="store_true")
p.add_argument("--interrupt", action="store_true")
p.add_argument(
    "--goal", help="Custom instruction for these generated documents (unscored)"
)
p.add_argument(
    "--expect",
    help="Independent expected Writer text or Calc B2 for a custom goal, never sent to BW",
)
args = p.parse_args()
args.stream_actions = args.stream_actions or args.joy_stream
if args.expect is not None and not args.goal:
    p.error("--expect requires --goal")
rng = random.Random(args.seed)
items = ["Relay", "Sensor", "Motor", "Adapter", "Display"]
rng.shuffle(items)
values = {key: rng.randint(120, 980) for key in items}
chosen = rng.choice(items)
code = "PO" + str(rng.randint(1000, 9999))
book = Workbook()
sheet = book.active
if not args.reverse:
    sheet.append(["Product", "Units"])
    for k, v in values.items():
        sheet.append([k, v])
else:
    sheet["A1"] = "Product"
    sheet["B1"] = "Order"
    sheet["A2"] = chosen
for col in "AB":
    sheet.column_dimensions[col].width = 25
for row in sheet:
    sheet.row_dimensions[row[0].row].height = 32
    for c in row:
        c.font = Font(name="Liberation Sans", size=16, bold=c.row == 1)
book.save(folder / "Orders.xlsx")
note = f"Product {chosen}   Order {code}" if args.reverse else "Draft"
(folder / "Report.rtf").write_text(r"{\rtf1\ansi\fs40 " + note + "}")
docs = {"Calc": folder / "Orders.ods", "Writer": folder / "Report.odt"}
for file, ext in [("Orders.xlsx", "ods"), ("Report.rtf", "odt")]:
    sp.run(
        [
            "libreoffice",
            "-env:UserInstallation=" + (folder / "convert").as_uri(),
            "--headless",
            "--convert-to",
            ext,
            file,
        ],
        cwd=folder,
        env={**os.environ, "SAL_USE_VCLPLUGIN": "svp"},
        check=True,
        timeout=20,
    )
goal = args.goal or (
    "Read the order ID in Writer. In Calc place only that ID in cell B2, commit it and save Calc. Leave Writer untouched."
    if args.reverse
    else f"Find the Units value for {chosen} in Calc. In Writer replace the entire draft with just that number, save Writer. Leave Calc untouched."
)
source = docs["Writer" if args.reverse else "Calc"]
original = source.read_bytes()


def check():
    doc = docs["Calc" if args.reverse else "Writer"]
    with ZipFile(doc) as z:
        root = ET.fromstring(z.read("content.xml"))
    if args.reverse:
        return sheet_matches(root, chosen, args.expect if args.goal else code)
    return "".join(root.find(".//{*}body").itertext()).strip() == (
        args.expect if args.goal else str(values[chosen])
    )


windows = {}
procs = []


def interrupt(window):
    other = "Calc" if window == "Writer" else "Writer"
    sp.run(["xdotool", "windowfocus", "--sync", windows[other]], check=True, timeout=2)


@asynccontextmanager
async def recording():
    if os.environ.get("RECORD") != "1":
        yield
        return
    proc = await asyncio.create_subprocess_exec(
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
        "-crf",
        "16",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        str(folder / "Office.mp4"),
        stdin=asyncio.subprocess.PIPE,
    )
    try:
        yield
    finally:
        try:
            await asyncio.wait_for(proc.communicate(b"q"), 8)
        finally:
            if proc.returncode is None:
                proc.kill()
                await proc.wait()
        if proc.returncode:
            raise RuntimeError("recording failed")


@asynccontextmanager
async def measure_save():
    if os.getenv("MATCH_SAVE") != "1":
        yield
        return
    dest = docs["Calc" if args.reverse else "Writer"]
    old = dest.stat().st_mtime_ns
    start = time.monotonic()

    async def watch():
        while True:
            try:
                if dest.stat().st_mtime_ns != old and check():
                    result["saved_ms"] = round((time.monotonic() - start) * 1000)
                    return
            except (OSError, BadZipFile, KeyError, ET.ParseError):
                pass  # LibreOffice may still be publishing the new archive.
            await asyncio.sleep(0.01)

    result["saved_ms"] = None
    task = asyncio.create_task(watch())
    try:
        yield
    finally:
        task.cancel()
        with suppress(asyncio.CancelledError):
            await task


async def trial():
    params = StdioServerParameters(
        command=os.environ["PILOT"],
        args=[
            "--mcp-office",
            windows["Calc"],
            windows["Writer"],
            "Calc" if args.reverse else "Writer",
        ],
        env={
            **{
                k: os.environ[k]
                for k in ["DISPLAY", "XAUTHORITY", "DESKTOP_PILOT_XVFB"]
            },
            "DESKTOP_PILOT_FAST_OFFICE": "1"
            if args.fast_office or args.stream_actions
            else "0",
        },
    )
    async with stdio_client(params) as (r, w), ClientSession(r, w) as s:
        await s.initialize()
        async with recording(), measure_save():
            if args.stream_actions:
                from stream_actions import run_stream

                result["elapsed_ms"] = await run_stream(
                    s,
                    goal,
                    folder,
                    result,
                    "Calc" if args.reverse else "Writer",
                    interrupt if args.interrupt else None,
                    joy=args.joy_stream,
                )
                await asyncio.sleep(0.4)
                return
            if args.freefall:
                from freefall_trial import trial as ff_trial

                await ff_trial(s, goal, folder, result, args.freefall)
                await asyncio.sleep(0.4)
                return
            result["elapsed_ms"] = await run(
                s,
                goal,
                folder,
                result["steps"],
                interrupt if args.interrupt else None,
                destination="Calc" if args.reverse else "Writer",
                video=args.video,
                live=args.live,
                observer=args.observer,
                direct=args.direct or args.direct_still,
                still=args.direct_still,
            )
            await asyncio.sleep(0.4)


result = {
    "goal": goal,
    "planner": "freefall" if args.freefall else "desktop-pilot",
    "seed": args.seed,
    "stream_actions": args.stream_actions,
    "fast_office": args.fast_office or args.stream_actions,
    "reverse": args.reverse,
    "interrupt": args.interrupt,
    "model": "JoyAI-VL-Interaction"
    if args.direct or args.direct_still or args.joy_stream
    else "coder390",
    "direct": args.direct or args.direct_still,
    "still": args.direct_still,
    "video": args.video,
    "live": args.live,
    "observer": args.observer,
    "steps": [],
    "verified": False,
}
try:
    for name, path in docs.items():
        proc = sp.Popen(
            [
                "libreoffice",
                "-env:UserInstallation=" + (folder / name).as_uri(),
                "--nologo",
                "--norestore",
                "--nofirststartwizard",
                str(path),
            ],
            start_new_session=True,
        )
        procs.append(proc)
        wid = sp.check_output(
            [
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--class",
                "libreoffice-" + name.lower(),
            ],
            text=True,
            timeout=15,
        ).splitlines()[0]
        time.sleep(0.7)
        title = sp.check_output(["xprop", "-id", wid, "WM_NAME"], text=True)
        if path.name not in title:
            raise RuntimeError(title)
        sp.run(
            [
                "xprop",
                "-id",
                wid,
                "-f",
                "_NET_WM_NAME",
                "8u",
                "-set",
                "_NET_WM_NAME",
                "DesktopPilot " + name,
            ],
            check=True,
        )
        windows[name] = wid
    if os.getenv("MATCH_OFFICE") == "guided":
        goal += (
            " Start in Calc. Press Alt+Tab to read Writer, then press Alt+Tab to return to Calc. Starting at A1, use Right and Down to select B2. Type the ID, press Tab to commit, then press Ctrl+S."
            if args.reverse
            else " Start in Calc. Remember the number, press Alt+Tab to switch to Writer, press Ctrl+A, type the number and press Ctrl+S."
        )
        goal += " Only finish after saving the edited file."
        result["goal"] = goal
    elif os.getenv("MATCH_OFFICE"):
        goal += " Use Alt+Tab to switch between the two open windows (Calc and Writer). Perform the edits yourself. Only report done after saving with Ctrl+S."
        result["goal"] = goal
    print(goal)
    asyncio.run(trial())
    result["source_unchanged"] = source.read_bytes() == original
    if not result["source_unchanged"]:
        raise RuntimeError("source changed")
    if not args.goal or args.expect is not None:
        result["verified"] = (
            check()
            and result["source_unchanged"]
            and (
                not args.interrupt
                or any(t.get("error") == "focus_lost" for t in result["steps"])
            )
        )
        if not result["verified"]:
            raise RuntimeError("disk or recovery check failed")
    else:
        result["verified"] = None
    print("verified" if result["verified"] else "unscored", result["elapsed_ms"], "ms")
finally:
    (folder / "result.json").write_text(json.dumps(result, indent=2))
    for proc in procs:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=6)
    for path in docs.values():
        (folder / f".~lock.{path.name}#").unlink(missing_ok=True)
    for name in [*docs, "convert"]:
        shutil.rmtree(folder / name, ignore_errors=True)
