"""Visual Calc client. Only isolated generated sample windows are supported."""

import asyncio
import base64
import io
import itertools
import json
import re
from time import monotonic

from bw_session import connection
from PIL import Image

PLAN = """Goal: fill the Units and Amount totals. Images in chronological order show column letters, headings and directly below them the TOTAL row. Align values vertically under their headings. Use ONLY latest totals. Output only JSON array [Units column letter,Amount column letter,Units value now,Amount value now,next action]. Blank=0. No currency or decimals. Next action is the letter of a blank target column, or SAVE if both filled. Compact JSON, no markdown."""


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def png(image, box):
    img = image.crop(box)
    buf = io.BytesIO()
    img.resize((img.width * 2, img.height * 2), Image.Resampling.NEAREST).save(
        buf, format="PNG"
    )
    return base64.b64encode(buf.getvalue()).decode()


def rect(x, y, w, h):
    return {"x": x, "y": y, "width": w, "height": h}


class Sheet:
    def __init__(self, img):
        # Detect colored bands and four column dividers from the initial view.
        px = img.load()

        def band(color):
            ys = [
                y
                for y in range(img.height)
                if sum(px[x, y] == color for x in range(0, img.width, 10)) > 30
            ]
            require(ys and ys[-1] - ys[0] < 60, "missing or ambiguous row")
            return ys[0], ys[-1] + 1

        top, end = band((21, 52, 82))
        self.y, bottom = band((188, 239, 228))
        height = end - top + 1
        require(
            80 < top < 180 and 24 <= height <= 55 and top < self.y, "unexpected sheet"
        )
        self.row = 1 + round((self.y - top) / height)
        require(
            4 <= self.row <= 12 and abs((self.row - 1) * height - (self.y - top)) < 6,
            "row spacing",
        )
        edges = [
            x
            for x in range(img.width)
            if all(px[x, y][:2] == (0, 0) for y in range(top - 14, top - 9))
        ][:5]
        require(
            len(edges) == 5
            and all(80 < b - a < 360 for a, b in itertools.pairwise(edges)),
            "column dividers",
        )
        self.cells = {
            col: rect(left + 1, self.y, right - left - 1, bottom - self.y)
            for col, left, right in zip("BCD", edges[1:], edges[2:])
        }
        self.header = img.crop((0, top - 18, edges[-1] + 6, end))
        self.total = (0, self.y, edges[-1] + 6, bottom)
        self.guard = rect(0, top - 18, edges[-1] + 6, bottom - top + 18)
        self.address = (0, top - 50, 130, top - 19)
        self.formula = (218, top - 50, 407, top - 19)
        self.top = top

    def icon(self, img, name):
        # Match sparse RGB features from the Calc gen icon theme. Reject ambiguity.
        p = img.load()
        if name == "sum":
            offsets = [(-5, -8), (4, -8), (-1, 0), (-6, 7), (5, 7), (-4, -6)]

            def match(x, y):
                return max(p[x, y]) < 110
        elif name == "accept":
            offsets = [(6, -6), (-7, 1), (-2, 5), (0, 0)]

            def match(x, y):
                r, g, b = p[x, y]
                return g - r > 65 and g - b > 45
        else:
            offsets = [(-7, 0), (-4, 2), (-4, -3), (-4, -6), (-2, 5), (5, 7)]

            def match(x, y):
                return p[x, y] == (146, 46, 155)

        ys = (
            range(10, self.top - 52)
            if name == "save"
            else range(self.top - 44, self.top - 24)
        )
        hits = [
            (x, y)
            for x in range(10, 400)
            for y in ys
            if all(match(x + dx, y + dy) for dx, dy in offsets)
        ]
        require(
            hits
            and max(x for x, y in hits) - min(x for x, y in hits) < 5
            and max(y for x, y in hits) - min(y for x, y in hits) < 5,
            "missing or ambiguous " + name,
        )
        return hits[len(hits) // 2]


async def run(session, folder, goals, log, model):
    async with connection() as proc, asyncio.timeout(40):
        await operate(session, folder, goals, log, model, proc)


async def operate(session, folder, goals, log, model, proc):
    async def infer(prompt, image, context):
        start = monotonic()
        req = {"model": model, "prompt": prompt, "png": image, "context": context}
        proc.stdin.write(json.dumps(req).encode() + b"\n")
        await proc.stdin.drain()
        line = await proc.stdout.readline()
        require(line, "BW disconnected")
        answer = (
            json.loads(line)["text"]
            .strip()
            .removeprefix("```json")
            .removesuffix("```")
            .strip()
        )
        log["predictions"].append(
            {
                "text": answer,
                "images": len(context) + 1,
                "ms": round(1000 * (monotonic() - start), 2),
            }
        )
        return answer

    async def call(tool, params):
        start = monotonic()
        r = await session.call_tool(tool, params)
        log["calls"].append(
            {
                "tool": tool,
                "ms": round((monotonic() - start) * 1000, 3),
                "error": r.isError,
            }
        )
        require(not r.isError, r.content[0].text)
        meta = r.structuredContent
        raw = base64.b64decode(r.content[1].data)
        img = Image.open(io.BytesIO(raw)).convert("RGB")
        require(img.size == (1024, 768), "unexpected display")
        (folder / f"{len(log['steps'])}.png").write_bytes(raw)
        log["monitor"] = meta["monitor"]
        return img, meta["frame_id"]

    img, frame = await call("observe", {"fps": 60})
    layout = Sheet(img)
    history = []
    pending = None
    mapping = None
    completed = set()
    while len(log["steps"]) < 10:
        if pending is None:
            total = img.crop(layout.total)
            panel = Image.new("RGB", (total.width, total.height + layout.header.height))
            panel.paste(layout.header)
            panel.paste(total, (0, layout.header.height))
            latest = png(panel, (0, 0, *panel.size))
            answer = await infer(PLAN, latest, history)
            proposal = json.loads(answer)
            require(isinstance(proposal, list) and len(proposal) == 5, "bad plan")
            units, amount, u, a, action = proposal
            require(
                all(isinstance(v, str) for v in [units, amount, action])
                and all(re.fullmatch(r"[0-9]{1,6}", str(v)) for v in [u, a]),
                "bad plan fields",
            )
            require(
                units in layout.cells and amount in layout.cells and units != amount,
                "invalid columns",
            )
            require(
                mapping is None or mapping == (units, amount), "column mapping changed"
            )
            mapping = (units, amount)
            values = {units: int(u), amount: int(a)}
            expected = {units: goals["Units"], amount: goals["Amount"]}
            for col, v in values.items():
                require(
                    v == expected[col] or (v == 0 and col not in completed),
                    "total mismatch",
                )
            history = [latest]
            if action == "SAVE":
                require(values == expected and completed, "early save")
                x, y = layout.icon(img, "save")
                watch = rect(x + 1, y - 9, 10, 10)
            else:
                require(action in values and not values[action], "invalid next cell")
                watch = layout.cells[action]
                x = watch["x"] + watch["width"] // 2
                y = watch["y"] + watch["height"] // 2
                interior = (
                    watch["x"] + 6,
                    watch["y"] + 6,
                    watch["x"] + watch["width"] - 6,
                    watch["y"] + watch["height"] - 6,
                )
                require(
                    img.crop(interior).getcolors(1)
                    == [
                        (
                            (watch["width"] - 12) * (watch["height"] - 12),
                            (188, 239, 228),
                        )
                    ],
                    "target not blank",
                )
                pending = action
        else:
            if log["steps"][-1]["action"] == pending:
                answer = await infer(
                    "Read the cell address in the text box, letter then digit. Output only the address.",
                    png(img, layout.address),
                    [],
                )
                require(answer == f"{pending}{layout.row}", "unexpected selection")
                action = "sum"
                x, y = layout.icon(img, action)
                watch = rect(x - 11, y - 11, 46, 23)
            else:
                answer = await infer(
                    "Transcribe the formula exactly, including the = sign. Output only the formula.",
                    png(img, layout.formula),
                    [],
                )
                formula = re.sub(r"\s", "", answer).upper()
                require(
                    formula == f"=SUM({pending}2:{pending}{layout.row - 1})",
                    "unexpected formula or selection",
                )
                action = "accept"
                x, y = layout.icon(img, action)
                watch = layout.cells[pending]
                completed.add(pending)
                pending = None
        point = {
            "x": x,
            "y": y,
            "guard": layout.guard,
            "watch": {"region": watch, "min_pixels": 15 if action == "SAVE" else 100},
        }
        log["steps"].append({"action": action, "click": [x, y], "verified": False})
        img, frame = await call(
            "act",
            {"frame_id": frame, "clicks": [point], "stable_ms": 75, "timeout_ms": 3000},
        )
        log["steps"][-1]["verified"] = True
        if action == "SAVE":
            return
    raise ValueError("action limit")
