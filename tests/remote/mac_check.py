"""Exercise only the built-in DesktopPilot Mac demo over a forwarded socket."""

import asyncio
import sys
from pathlib import Path

from live_channel import Remote


async def main():
    remote = await Remote.connect(sys.argv[1])
    out = Path(sys.argv[2])
    try:

        async def observe(file):
            image, state, stats = await remote.observe()
            if state["window"]["title"] != "DesktopPilot Demo":
                raise ValueError("expected built-in Mac demo")
            print(file, stats, flush=True)
            image.save(out / (file + ".png"))
            return state

        first = await observe("start")
        number = next(c["name"] for c in first["controls"] if c["id"] == "ticket")
        stable = await observe("stable")
        assert first == stable
        action = {"op": "set_text", "id": "field", "value": number}
        reply = await remote.act(first["frame"], action)
        print(reply)
        assert reply["ok"]
        assert (await remote.act(first["frame"], action))["error"] == "expired_frame"
        typed = await observe("typed")
        assert (await remote.act(typed["frame"], {"op": "invoke", "id": "verify"}))[
            "ok"
        ]
        result = await observe("verified")
        assert any(x["name"] == "Verified" for x in result["controls"])
        print("Mac remote demo verified")
    finally:
        remote.writer.close()
        await remote.writer.wait_closed()


asyncio.run(main())
