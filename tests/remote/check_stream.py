"""Validate the Mac LiveSession fixture via a forwarded socket, with and without codecs."""

import asyncio
import hashlib
import json
import sys
from pathlib import Path

from live_channel import Remote


async def check():
    refs = list(map(json.loads, sys.stdin))
    results = []
    for hybrid in (True, False):
        remote = await Remote.connect(sys.argv[1])
        if hybrid:
            remote.codecs = remote.decoder.available()
        try:
            for ref in refs:
                im, state, stats = await remote.observe()
                if stats["lossless"]:
                    assert hashlib.sha256(im.tobytes()).hexdigest() == ref["reference"]
                else:
                    assert hybrid and not state["controls"]
                    assert (
                        await remote.act(state["frame"], {"op": "invoke", "id": "test"})
                    )["error"] == "preview_only"
                if hybrid:
                    assert stats["kind"] == ref["packet"]["kind"], stats
                results.append({**stats, "hybrid": hybrid, "phase": ref["phase"]})
        finally:
            remote.writer.close()
            await remote.writer.wait_closed()
        print(
            "hybrid" if hybrid else "png",
            sum(x["bytes"] for x in results if x["hybrid"] == hybrid),
        )
    Path(sys.argv[2]).write_text(json.dumps(results, indent=2))


asyncio.run(check())
