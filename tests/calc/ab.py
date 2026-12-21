"""Paired Calc benchmark. Each trial has a new document and office process."""

import argparse
import asyncio
import base64
import json
import math
import os
import shutil
import signal
import statistics
import subprocess as sp
from pathlib import Path
from time import monotonic, sleep
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZipFile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

POINTS = [(626, 332), (174, 89), (198, 89), (363, 331), (173, 89), (198, 89), (82, 32)]
EXPECTED = {"of:=SUM([.B2:.B5])": "60", "of:=SUM([.D2:.D5])": "808"}


def formulas(path):
    with ZipFile(path) as f:
        root = ET.fromstring(f.read("content.xml"))
    t = "{urn:oasis:names:tc:opendocument:xmlns:table:1.0}"
    o = "{urn:oasis:names:tc:opendocument:xmlns:office:1.0}"
    return {
        c.get(t + "formula"): c.get(o + "value")
        for c in root.iter(t + "table-cell")
        if c.get(t + "formula")
    }


def click(x, y, index, options):
    point = {"x": x, "y": y}
    if options.ocr and index in (2, 5):
        amount = index == 2
        point["ocr"] = {
            "region": {
                "x": 560 if amount else 316,
                "y": 317,
                "width": 138 if amount else 90,
                "height": 30,
            },
            "equals": "$808.00" if amount else "60",
        }
    if options.reject_wrong_total and index == 5:
        point["ocr"]["equals"] = "61"
    if options.regional:

        def rect(x, y, w, h):
            return {"x": x, "y": y, "width": w, "height": h}

        # Include all order cells in the guard. The engine also checks the button.
        point["guard"] = rect(32, 109, 676, 243)
        amount = rect(554, 313, 153, 38)
        units = rect(309, 313, 106, 38)
        edit = rect(163, 78, 46, 23)
        saved = rect(83, 23, 10, 10)
        region = [amount, edit, amount, units, edit, units, saved][index]
        point["watch"] = {"region": region, "min_pixels": 15 if index == 6 else 100}
    return point


async def trial(s, folder, row, live, save_wait_ms, options):
    batch = row["mode"] == "batch"
    await s.initialize()
    if live:
        input("Enter to start " + row["mode"] + "> ")
    start = monotonic()

    async def call(name, args):
        if options.crop:
            args["crop"] = {"x": 0, "y": 0, "width": 720, "height": 360}
        t = monotonic()
        r = await s.call_tool(name, args)
        ms = (monotonic() - t) * 1000
        payload = json.loads(r.content[0].text)
        entry = {
            "tool": name,
            "ms": round(ms, 3),
            "error": payload.get("error"),
            "steps": len(payload.get("steps", [])),
            "ignored": sum(
                t.get("ignored_outside_guard", False) for t in payload.get("steps", [])
            ),
            "monitor": payload.get("monitor"),
            "read": [t["text"] for t in payload.get("steps", []) if "text" in t],
        }
        if options.bw:
            row["bw"] = payload
        row["calls"].append(entry)
        if r.isError:
            if (
                (live or options.pause_ms)
                and entry["error"] == "stale_frame"
                and not entry["steps"]
            ):
                print("stale_frame: no input sent, observing again")
                return await call("observe", {})
            raise RuntimeError(payload)
        if (payload["width"], payload["height"]) != (1024, 768):
            raise RuntimeError("window size changed")
        png = base64.b64decode(r.content[1].data)
        entry["png_bytes"] = len(png)
        if live or options.bw:
            path = folder / f"{len(row['calls'])}.png"
            path.write_bytes(png)
            print("FRAME", path.absolute())
        return payload["frame_id"]

    if options.visual:
        import visual_calc

        log = row["bw"] = {
            "calls": row["calls"],
            "model": options.model,
            "predictions": [],
            "steps": [],
        }
        await visual_calc.run(
            s,
            folder,
            json.loads(Path("expected.json").read_text())["totals"],
            log,
            options.model,
        )
        done = len(POINTS)
    elif options.bw:
        await call(
            "bw_run",
            {
                "timeout_ms": 20000,
                "pipeline": row["mode"] == "bw",
                "model": options.model,
            },
        )
        done = len(POINTS)
    else:
        frame = await call("observe", {"fps": options.fps})
        done = 0
    while done < len(POINTS):
        if len(row["calls"]) > 35:
            raise RuntimeError("too many stale frames")
        if options.pause_ms:
            await asyncio.sleep(options.pause_ms / 1000)
        count = len(POINTS) if batch else 1
        if live:
            raw = input(f"{row['mode']} step {done + 1}, {count} click(s)> ")
            points = [tuple(map(int, p.split())) for p in raw.split(",")]
            if points != POINTS[done : done + count]:
                raise ValueError("different click sequence")
        else:
            points = POINTS[done : done + count]
        frame = await call(
            "act",
            {
                "frame_id": frame,
                "stable_ms": options.stable_ms,
                "timeout_ms": 8000,
                "clicks": [
                    click(x, y, i, options) for i, (x, y) in enumerate(points, done)
                ],
            },
        )
        if row["calls"][-1]["tool"] == "act":
            done += count
    row["elapsed_ms"] = round((monotonic() - start) * 1000, 3)
    # The toolbar can repaint before Calc atomically replaces the ODS file.
    # Poll only the file. Never repeat Save or any other input.
    deadline = monotonic() + save_wait_ms / 1000
    while True:
        try:
            row["formulas"] = formulas(folder / "Order.ods")
        except (BadZipFile, FileNotFoundError, ET.ParseError):
            row["formulas"] = None
        row["ok"] = row["formulas"] == (
            json.loads(Path("expected.json").read_text())["formulas"]
            if options.visual
            else EXPECTED
        )
        if row["ok"] or monotonic() >= deadline:
            break
        await asyncio.sleep(0.025)
    row["checked_ms"] = round((monotonic() - start) * 1000, 3)
    if not row["ok"]:
        row["error"] = "incorrect saved formulas"


def run_one(folder, mode, options):
    folder.mkdir()
    doc = folder / "Order.ods"
    shutil.copyfile("Order.ods", doc)
    office = sp.Popen(
        [
            "libreoffice",
            "-env:UserInstallation=" + (folder / "profile").as_uri(),
            "--nologo",
            "--norestore",
            "--nofirststartwizard",
            str(doc),
        ],
        start_new_session=True,
        stderr=sp.DEVNULL,
    )
    row = {
        "options": vars(options),
        "mode": mode,
        "run": folder.name,
        "ok": False,
        "calls": [],
    }
    try:
        wid = sp.check_output(
            [
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--class",
                "libreoffice-calc",
            ],
            text=True,
            timeout=12,
        ).splitlines()[0]
        sleep(0.65)
        title = sp.check_output(["xprop", "-id", wid, "WM_NAME"], text=True)
        if "Order.ods" not in title:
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
                "DesktopPilot Order.ods",
            ],
            check=True,
        )
        server = StdioServerParameters(
            command=os.environ["PILOT"],
            args=["--mcp-calc", wid] + (["--bw"] if options.bw else []),
            env={
                k: os.environ[k]
                for k in [
                    "DISPLAY",
                    "XAUTHORITY",
                    "DESKTOP_PILOT_XVFB",
                    "SSH_AUTH_SOCK",
                ]
                if k in os.environ
            },
        )

        async def test_session():
            async with stdio_client(server) as (r, w), ClientSession(r, w) as s:
                try:
                    await trial(
                        s, folder, row, options.live, options.save_wait_ms, options
                    )
                except (RuntimeError, ValueError, OSError) as e:
                    row["error"] = str(e)

        asyncio.run(test_session())
    except (sp.SubprocessError, OSError, RuntimeError) as e:
        row["error"] = repr(e)
    finally:
        if office.poll() is None:
            os.killpg(office.pid, signal.SIGTERM)
            office.wait(timeout=5)
        shutil.rmtree(folder / "profile", ignore_errors=True)
    if options.reject_wrong_total:
        row["saved_formulas"] = formulas(doc)
        row["ok"] = bool(
            row["calls"]
            and row["calls"][-1]["error"]
            == ("bw_unexpected_state" if options.bw else "text_mismatch")
            and sum(call["steps"] for call in row["calls"]) == 6
            and doc.read_bytes() == Path("Order.ods").read_bytes()
        )
        row["expected_rejection"] = row["ok"]
    row["tool_ms"] = round(sum(c["ms"] for c in row["calls"]), 3)
    if row.get("expected_rejection"):
        print(row["run"], "refused Save as expected, file unchanged")
    elif row["ok"] and options.visual:
        print(
            row["run"],
            row["elapsed_ms"],
            "ms",
            row["formulas"],
            [s["action"] for s in row["bw"]["steps"]],
        )
    elif row["ok"] and options.bw:
        print(
            row["run"],
            row["elapsed_ms"],
            "ms",
            row["formulas"],
            "BW predictions",
            [s["prediction"] for s in row["bw"]["steps"]],
        )
    else:
        print(row["run"], row["ok"], row.get("elapsed_ms"), row.get("error", ""))
    with open("results.jsonl", "a") as f:
        print(json.dumps(row), file=f)
    return row


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--pairs", type=int)
    p.add_argument("--model", choices=["coder390", "qwen3-vl-8b"])
    p.add_argument("--prefill", action="store_true")
    p.add_argument("--visual", action="store_true")
    p.add_argument("--bw", action="store_true")
    p.add_argument("--compare-bw", action="store_true")
    p.add_argument("--live", action="store_true")
    p.add_argument("--save-wait-ms", type=int, default=0)
    p.add_argument("--fps", type=int, choices=[0, 30, 60], default=0)
    p.add_argument("--stable-ms", type=int, default=120)
    p.add_argument("--pause-ms", type=int, default=0)
    p.add_argument("--regional", action="store_true")
    p.add_argument("--ocr", action="store_true")
    p.add_argument("--crop", action="store_true")
    p.add_argument(
        "--reject-wrong-total",
        action="store_true",
        help="negative test: introduce a one-unit discrepancy before Save",
    )
    args = p.parse_args()
    if args.visual:
        if args.reject_wrong_total or args.compare_bw:
            p.error("incompatible visual test options")
        args.bw = True
    if not args.model:
        args.model = "coder390" if args.visual else "qwen3-vl-8b"
    if args.compare_bw:
        args.bw = True
    if args.pairs is None:
        args.pairs = 1 if args.bw else 30
    if args.bw:
        args.fps, args.stable_ms = 60, 75 if args.visual else 35
    if args.bw and any((args.ocr, args.live, args.crop, args.regional, args.pause_ms)):
        p.error("--bw runs its own fixed policy")
    if not 0 <= args.save_wait_ms <= 10000 or args.pairs < 1:
        p.error("invalid limits")
    if args.reject_wrong_total and not (args.ocr or args.bw):
        p.error("--reject-wrong-total requires --ocr or --bw")
    if args.prefill and not args.visual:
        p.error("--prefill requires --visual")
    assert len(formulas("Order.ods")) == int(args.prefill)
    rows = []
    modes = ["bw"] if args.bw else ["batch", "step"]
    if args.compare_bw:
        modes.append("serial")
    for i in range(args.pairs):
        for mode in modes if i % 2 == 0 else reversed(modes):
            rows.append(run_one(Path.cwd() / f"{i:02}-{mode}", mode, args))
    for mode in modes:
        times = sorted(
            r["elapsed_ms"]
            for r in rows
            if r["mode"] == mode and r["ok"] and "elapsed_ms" in r
        )
        if times:
            print(
                mode,
                len(times),
                "success, p50/p95",
                statistics.median(times),
                times[math.ceil(len(times) * 0.95) - 1],
            )
    if not all(r["ok"] for r in rows):
        raise SystemExit(1)


main()
