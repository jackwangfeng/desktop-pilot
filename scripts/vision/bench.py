import base64
import io
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image
from vision.client import QUESTION as question
from vision.client import command

order = "Before the final black screen, in which order did two solid colors appear? A: yellow then blue. B: blue then yellow. C: neither."


def pack(im):
    b = io.BytesIO()
    im.convert("RGB").resize((384, 288), Image.Resampling.BILINEAR).save(
        b, format="PNG", compress_level=2
    )
    return base64.b64encode(b.getvalue()).decode()


def run(name, folders):
    rows = []
    with subprocess.Popen(
        command(name), stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as p:

        def send(im, q, expected, reset=False):
            data = (
                json.dumps({"png": pack(im), "question": q, "reset": reset}).encode()
                + b"\n"
            )
            t = time.monotonic()
            p.stdin.write(data)
            p.stdin.flush()
            r = json.loads(p.stdout.readline())
            r.update(rtt=round((time.monotonic() - t) * 1000, 1), expected=expected)
            print(name, r, flush=True)
            return r

        send(Image.new("RGB", (384, 288), "black"), question, "C", True)
        for f in folders:
            for i, step in enumerate(
                json.loads((f / "result.json").read_text())["steps"]
            ):
                with Image.open(f / f"{i:02}.png") as im:
                    rows.append(
                        send(
                            im,
                            question,
                            {"Calc": "A", "Writer": "B"}[step["window"]],
                            i == 0,
                        )
                    )
        for k in ["A", "B"]:
            for i, c in enumerate(
                (["yellow", "blue"] if k == "A" else ["blue", "yellow"]) + ["black"]
            ):
                rows.append(
                    send(
                        Image.new("RGB", (384, 288), c),
                        order if i == 2 else "",
                        k if i == 2 else None,
                        i == 0,
                    )
                )
        p.stdin.close()
        p.wait(timeout=5)
    for i, row in enumerate(rows):
        if row["after"] <= row["before"] or (
            row["before"] and row["before"] != rows[i - 1]["after"]
        ):
            raise RuntimeError("cache continuity failed")
    Path("target/live").mkdir(exist_ok=True, parents=True)
    Path(f"target/live/{name}.json").write_text(json.dumps(rows, indent=2))
    office = rows[:-6]
    print(
        name,
        "Office",
        sum(r["answer"] == r["expected"] for r in office),
        len(office),
        "temporal",
        sum(r["answer"] == r["expected"] for r in rows[-6:] if r["expected"]),
        "median",
        *[statistics.median(r[k] for r in office) for k in ("prefill_ms", "ms", "rtt")],
    )


if __name__ == "__main__":
    for name in ["joy", "mini"]:
        run(name, list(map(Path, sys.argv[1:])))
