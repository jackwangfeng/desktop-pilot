"""Exercise fused MCP observations over a live non-VNC session."""

import asyncio
import base64
import io
import json
import os
from pathlib import Path

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from PIL import Image


async def run():
    params = StdioServerParameters(
        command="target/release/pilot-mcp",
        args=[str(Path(os.environ["RUN"]) / "controls.sock")],
    )
    async with stdio_client(params) as (r, w), ClientSession(r, w) as client:
        await client.initialize()

        async def observe():
            response = await client.call_tool("remote_observe", {})
            text, pic = response.content
            data = json.loads(text.text)
            image = Image.open(io.BytesIO(base64.b64decode(pic.data)))
            assert list(image.size) == data["window"]["rect"][2:]
            return data, image.convert("RGB")

        a, img = await observe()
        field = next(c for c in a["controls"] if "set_text" in c["actions"])
        params = {
            "frame": a["frame"],
            "control_id": field["id"],
            "op": "set_text",
            "value": "42",
        }
        assert (await client.call_tool("remote_act", params)).structuredContent["ok"]
        assert (await client.call_tool("remote_act", params)).structuredContent[
            "error"
        ] == "expired_frame"
        await asyncio.sleep(0.3)
        b, img2 = await observe()
        assert (
            img != img2 and b["frame"] != a["frame"] and b["stats"]["kind"] == "patch"
        )
        async def wait_for(name, **options):
            reply = await client.call_tool("remote_wait_for", {"name": name, **options})
            assert not reply.isError, reply.content
            return reply.structuredContent

        assert (await wait_for("Verified", timeout_ms=150))["error"] == "wait_timeout"
        ticket = next(c["name"] for c in b["controls"] if c["name"].isdigit())
        field = await wait_for("Ticket number")
        assert field["ok"]
        edit = {"frame": field["frame"], "control_id": field["control"]["id"],
                "op": "set_text", "value": ticket}
        assert (await client.call_tool("remote_act", edit)).structuredContent["ok"]
        button = await wait_for("Verify")
        click = {"frame": button["frame"], "control_id": button["control"]["id"], "op": "invoke"}
        click["expect"] = {"name":"Verify"}
        assert (await client.call_tool("remote_act_and_wait", click)).structuredContent["error"] == "already_present"
        click["expect"] = {"name":"Verified","role":"label"}
        result = (await client.call_tool("remote_act_and_wait", click)).structuredContent
        assert result["verified"] and result["acknowledged"]
        assert result["ok"] and result["control"]["name"] == "Verified", result
        assert (Path(os.environ["RUN"]) / "receipt").read_text() == ticket
        print("MCP controls, pixels, replay protection, timeout and verified receipt passed")


asyncio.run(run())
