"""Replay seven isolated Calc screenshots. Sends cropped regions to both BW models."""

import base64
import io
import json
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image


def im(i, area):
    img = Image.open(Path(sys.argv[1]) / f"{i}.png").crop(area).convert("RGB")
    buf = io.BytesIO()
    img.resize((img.width * 2, img.height * 2), Image.Resampling.NEAREST).save(
        buf, format="PNG"
    )
    return {
        "type": "image_url",
        "image_url": {
            "url": "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()
        },
    }


for i in [1, 4, 7, 2, 3, 5, 6]:
    if i in [1, 4, 7]:
        prompt = "Goal: fill the Units and Amount totals. First image shows headers and column letters. Following images show TOTAL row in chronological order. Use ONLY latest totals. Output only JSON array [Units column letter,Amount column letter,Units value now,Amount value now,next action]. Blank=0. No currency or decimals. Next action is the letter of a blank target column, or SAVE if both filled."
        content = [im(1, (0, 105, 716, 165))] + [
            im(n, (0, 285, 716, 358)) for n in [1, 4, 7] if n <= i
        ][-2:]
    else:
        prompt = "If the formula bar on the right shows =SUM, output its exact formula e.g. =SUM(C2:C8). Otherwise output only the cell address from the leftmost name box. No markdown."
        content = [im(i, (0, 74, 403, 105))]
    for model, port in [("qwen3-vl-8b", 8081), ("coder390", 8103)][
        :: 1 if i % 2 else -1
    ]:
        d = {
            "model": model,
            "messages": [
                {
                    "role": "user",
                    "content": content + [{"type": "text", "text": prompt}],
                }
            ],
            "temperature": 0,
            "max_tokens": 64,
        }
        if port == 8103:
            d["chat_template_kwargs"] = {"enable_thinking": False}
        t = time.monotonic()
        r = subprocess.check_output(
            [
                "ssh",
                "bw",
                f'curl -sS --max-time 12 -H "Content-Type: application/json" --data-binary @- http://127.0.0.1:{port}/v1/chat/completions',
            ],
            input=json.dumps(d).encode(),
        )
        j = json.loads(r)
        print(
            json.dumps(
                {
                    "frame": i,
                    "model": model,
                    "ms": round((time.monotonic() - t) * 1000),
                    "text": j["choices"][0]["message"]["content"],
                    "prompt": prompt,
                }
            ),
            flush=True,
        )
