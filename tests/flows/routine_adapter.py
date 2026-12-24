"""Loopback-only Freefall routine storage for the private macOS FixtureApp test."""

import asyncio
import json
import sys
import uuid
from pathlib import Path

from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

TERMS = {"Hazel", "Lilac", "Birch", "Olive"}
REQUEST = "In FixtureApp only, enter the exact text Hazel in the search field, then press the Search button once. Stop when Completed is shown."


if len(sys.argv) == 5:
    from mac_routines import goal

    REQUEST = goal(sys.argv[4])
    TERMS = {sys.argv[4]}


async def bridge(client):
    saved = Path(sys.argv[3]) / "routine.json"
    async with connect(
        f"ws://127.0.0.1:{int(sys.argv[2])}/v1/session", max_size=8388608, proxy=None
    ) as brain:

        async def upstream():
            initialized = False
            async for msg in client:
                if isinstance(msg, str):
                    event = json.loads(msg)
                    data = event["data"]
                    if event["type"] == "session.create":
                        if (
                            initialized
                            or data.get("target_app") != "FixtureApp"
                            or data.get("capture") != "app"
                        ):
                            raise ValueError("only isolated FixtureApp allowed")
                        initialized = True
                        data["capabilities"].append("routines")
                        msg = json.dumps(event)
                    elif event["type"] == "input.text.append":
                        request = data["text"]
                        if request != REQUEST:
                            verb, term = request.split()
                            if verb != "run" or term not in TERMS:
                                raise ValueError("unexpected task")
                            if not saved.exists():
                                await client.close(
                                    code=1008, reason="no recorded routine"
                                )
                                return
                            plan = json.loads(saved.read_text())
                            if (
                                plan["request"] != REQUEST
                                or plan["target"] != "FixtureApp"
                            ):
                                raise ValueError("different task")
                            # For new terms only the request parameter changes.
                            # No modification of steps, targets or model output.
                            if len(sys.argv) == 4:
                                plan["request"] = REQUEST.replace("Hazel", term)
                            registration = dict(
                                event,
                                type="routines.set",
                                id="evt_" + uuid.uuid4().hex[:20],
                                data={"routines": [{"name": term, "plan": plan}]},
                            )
                            await brain.send(json.dumps(registration))
                            data["routine_only"] = True
                            msg = json.dumps(event)
                if not initialized:
                    raise ValueError("missing session")
                await brain.send(msg)

        async def downstream():
            async for msg in brain:
                if isinstance(msg, str):
                    event = json.loads(msg)
                    data = event["data"]
                    if event["type"] == "task.updated" and "routine" in data:
                        plan = data["routine"]
                        if data["state"] == "done" and plan["request"] == REQUEST:
                            saved.write_text(json.dumps(plan, indent=2))
                    if event["type"] in ("session.created", "task.updated", "error"):
                        print(
                            event["type"],
                            data.get("state"),
                            data.get("code"),
                            saved.exists(),
                            flush=True,
                        )
                await client.send(msg)

        tasks = [asyncio.create_task(coro()) for coro in (upstream, downstream)]
        done, pending = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task in pending:
            task.cancel()
        await asyncio.gather(*pending, return_exceptions=True)
        for task in done:
            try:
                task.result()
            except ConnectionClosed as exc:
                print("session closed", str(exc), flush=True)


async def main():
    async with serve(bridge, "127.0.0.1", int(sys.argv[1]), max_size=8388608):
        await asyncio.Future()


if __name__ == "__main__":
    asyncio.run(main())
