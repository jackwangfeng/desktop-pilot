"""Supplemental one-field skill trials. Use the original offline page and scorer.

Only the task parameter and visible field label are bound. The skill has no DOM
write path. All writes pass through Site.element and the original MCP backend.
"""

import asyncio
import base64
import json
import os
import sys
import tempfile
import time
import traceback
from pathlib import Path

import sites
from native_core import Core

# Fixed before training, drawn from task prompts and previously visible labels.
# An explicit input grant is extra information vs. the general web controllers.
CASES = {
    "epoch": ("Timestamp", "1700000123"),
    "words": (
        "Start typing, or copy and paste your document here...",
        "Pine river valley",
    ),
    "search": ("Enter your search term", "alpine lakes"),
    "iana": ("Search Term", "museum"),
    "python": ("Quick search", "itertools"),
    "wolf": ("WolframAlpha input field", "solar eclipse"),
    "miles": ("km", "10"),
}


async def run_skill(site, goal, folder, result, port):
    root = folder.parent
    field, value = CASES[result["task"]]
    url = result["url"]
    assert value in goal
    report = root / "library"
    trained = result["engine"] == "learn"
    if not trained:
        previous = json.loads(
            (root / (result["task"] + "-learn") / "result.json").read_text()
        )
        if not previous["verified"] or not previous.get("skill", {}).get("skill_saved"):
            result["status"] = "no_verified_skill"
            return
    core = Core(True)

    async def serve(reader, writer):
        fid = None
        table = None
        try:
            while line := await reader.readline():
                req = json.loads(line)
                if await site.read("location.origin+location.pathname") != url:
                    raise ValueError("page_changed")
                if req == {"op": "live", "controls_only": True}:
                    frame = await site.call_tool("observe", {})
                    fid = frame.structuredContent["frame_id"]
                    if not result["tables"]:
                        (folder / "00.png").write_bytes(
                            base64.b64decode(frame.content[1].data)
                        )
                    table = await site.wait_for(len(result["tables"]) + 1, 1024, 768)
                    fields = [
                        el
                        for el in table.elements.values()
                        if el.get("title") == field
                        and el["role"] in ("AXTextField", "AXTextArea", "AXSearchField")
                    ]
                    if len(fields) != 1:
                        raise ValueError("missing_or_ambiguous_field")
                    el = fields[0]
                    controls = [
                        {
                            "id": "page",
                            "role": "heading",
                            "name": url,
                            "enabled": True,
                            "actions": [],
                        },
                        {
                            "id": "field",
                            "role": el["role"],
                            "name": field,
                            "enabled": el.get("enabled", True),
                            "actions": ["set_text"],
                        },
                    ]
                    if el.get("value") == value:
                        controls.append(
                            {
                                "id": "readback",
                                "name": "Value read back",
                                "role": "status",
                                "enabled": True,
                                "actions": [],
                            }
                        )
                    state = {
                        "window": {"title": url, "xid": 1, "rect": [0, 0, 1024, 768]},
                        "controls": controls,
                    }
                    reply = core.process({"op": "observe"}, state=state)
                    reply["controls_only"] = True
                else:
                    if fid is None or result["steps"]:
                        raise ValueError("duplicate_or_stale_write")
                    action = core.process(req, state=state)
                    if not (
                        action["execute"]
                        and action["op"] == "set_text"
                        and action["id"] == "field"
                        and action["value"] == value
                    ):
                        raise ValueError("outside_scope")
                    start = time.monotonic()
                    step = {
                        "response": "type " + field,
                        "at": round(1000 * (start - site.start)),
                    }
                    result["steps"].append(step)
                    response = await site.element(el, value, fid, replace=True)
                    step["ms"] = round(1000 * (time.monotonic() - start))
                    if response.isError:
                        raise ValueError("host_refused")
                    reply = {"ok": True}
                writer.write(json.dumps(reply).encode() + b"\n")
                await writer.drain()
        except Exception as exc:  # noqa: BLE001 - retain adapter failures
            result["adapter_error"] = str(exc)
            print(traceback.format_exc())
        finally:
            writer.close()

    task = folder / "task.json"
    model = folder / "teacher.json"
    values = folder / "values.json"
    task.write_text(
        json.dumps(
            {
                "goal": goal,
                "allow": {"set_text": [field]},
                "expect": {"name": "Value read back", "role": "status"},
            }
        )
    )
    values.write_text(json.dumps({field: value}))
    if trained:
        model.write_text(
            json.dumps({"provider": "openai", "model": "coder390", "port": port})
        )
    with tempfile.TemporaryDirectory() as tmp:
        sock = Path(tmp) / "lab.sock"
        async with await asyncio.start_unix_server(serve, sock):
            child = await asyncio.create_subprocess_exec(
                "target/release/pilot-agent",
                task,
                model,
                "--skills",
                report,
                values,
                "--write",
                "--socket",
                sock,
                stdout=asyncio.subprocess.PIPE,
            )
            try:
                data, _ = await child.communicate()
            finally:
                if child.returncode is None:
                    child.kill()
                    await child.wait()
    result["skill"] = json.loads(data)
    result["status"] = result["skill"].get("error") or result["skill"].get("skill_mode")
    if result["skill"].get("ok") and result["status"] != result["engine"]:
        raise ValueError("wrong_mode")


if __name__ == "__main__":
    task, engine, port = sys.argv[1:]
    folder = Path(os.environ["RUN"])
    assert task in CASES and engine in ("learn", "replay", "ff")
    result = {
        "task": task,
        "engine": engine,
        "tables": [],
        "steps": [],
        "samples": [],
        "verified": False,
    }
    # Give both controllers the same explicit field binding. Freefall still
    # has to resolve it from the table and apply its own safety policy.
    url, goal, check = sites.CASES[task]
    field, value = CASES[task]
    sites.CASES[task] = (
        url,
        f'{goal} Replace only the field labeled "{field}" with exactly "{value}".',
        check,
    )
    sites.run = run_skill
    try:
        asyncio.run(sites.test(task, engine, port, folder, result))
    except Exception:  # noqa: BLE001 - retain all trials
        result["error"] = traceback.format_exc()
        print(result["error"])
    finally:
        (folder / "result.json").write_text(json.dumps(result, indent=2))
        print(
            task,
            engine,
            result["verified"],
            result.get("status"),
            result["samples"][-1:],
        )
