"""Use the same local OpenAI-compatible port, no task history or learned skills."""

import asyncio
import io
import json
import subprocess as sp
import sys
import tempfile
from pathlib import Path

from mac_mini import receive, send
from mac_routines import goal, now
from mac_skills import BIN, FIELDS, run
from PIL import Image
from skydive_agent.agent.runtime import SkyDiveRuntime
from skydive_agent.audio.asr import MockASR
from skydive_agent.config import AppConfig
from skydive_agent.types import ActionResult, ScreenFrame


class FixtureBridge:
    def __init__(self, child, window, folder):
        self.child = child
        self.window = window
        self.folder = folder
        self.actions = []

    def capture(self, seq):
        w = self.window
        with tempfile.NamedTemporaryFile(dir=self.folder, suffix=".png") as fp:
            sp.run(
                ["/usr/sbin/screencapture", "-x", "-o", "-l", str(w["xid"]), fp.name],
                check=True,
                timeout=3,
            )
            with Image.open(fp.name) as image:
                size = tuple(w["rect"][2:])
                if image.size not in (size, tuple(2 * v for v in size)):
                    raise RuntimeError("unexpected capture bounds")
                buf = io.BytesIO()
                image.convert("RGB").resize(size).save(buf, "JPEG", quality=90)
        return ScreenFrame(buf.getvalue(), *size, seq=seq)

    async def execute(self, cmd, frame):
        start = now()
        self.actions.append(cmd.verb)
        x, y, w, h = self.window["rect"]
        if cmd.verb in ("say", "done", "noop", "escalate"):
            return ActionResult(cmd)
        line = None
        if cmd.verb == "click":
            a, b = cmd.args["x"], cmd.args["y"]
            if 0 <= a < w and 32 <= b < h:
                line = f"click {x + int(a)} {y + int(b)}"
        if cmd.verb == "type" and cmd.args["text"] in ("Hazel", "Rome", "Pine"):
            line = "type " + json.dumps(cmd.args["text"])
        if not line or len(self.actions) > 30:
            return ActionResult(cmd, ok=False, error="outside_fixture_scope")
        ok = send(self.child, line) == "OK"
        return ActionResult(cmd, ok=ok, elapsed_ms=1000 * (now() - start))


async def mini_task(port, bridge, kind, memory=False):
    cfg = AppConfig()
    cfg.vad.backend = "energy"
    cfg.context.runs_dir = str(bridge.folder)
    cfg.context.restore_recent_memory = memory
    cfg.context.persistent_desktop_memory = memory
    cfg.agent.device_target = "macos"
    cfg.agent.allow_slow_bash = False
    cfg.agent.dry_run = False
    cfg.agent.max_steps_per_task = 8
    cfg.llm.base_url = f"http://127.0.0.1:{port}/v1"
    cfg.llm.api_key_cleared = True
    cfg.llm.dialect = "qwen4"
    cfg.llm.model = "coder390"
    runtime = SkyDiveRuntime(
        cfg, asr=MockASR(), executor=bridge, frame_provider=bridge.capture
    )
    counts = {"fast": 0, "reflect": 0}
    restored = any(t.tag == "prior_memory_digest" for t in runtime.memory._turns)
    fast = runtime.llm.stream_fast_action
    reflect = runtime.llm.reflect_low_thinking

    def counted_fast(*args, **kwargs):
        counts["fast"] += 1
        return fast(*args, **kwargs)

    async def counted_reflect(*args, **kwargs):
        counts["reflect"] += 1
        return await reflect(*args, **kwargs)

    runtime.llm.stream_fast_action = counted_fast
    runtime.llm.reflect_low_thinking = counted_reflect
    calls = []
    runtime.on_event(lambda e: calls.append(e.type))
    try:
        start = now()
        try:
            result = await asyncio.wait_for(runtime.submit_text(goal(kind)), 25)
        except TimeoutError:
            result = {"status": "timeout"}
        elapsed = round((now() - start) * 1000, 1)
        print(
            "trace",
            result["status"],
            result.get("error", "")[:160],
            bridge.actions,
            sorted(set(calls)),
            flush=True,
        )
        if memory:
            print("memory", json.dumps({"restored": restored, **counts}), flush=True)
        ok = result["status"] == "completed"
        return (
            start,
            {"elapsed_ms": elapsed, "error": None if ok else result["status"]},
            result.get("total_steps"),
            ok,
        )
    finally:
        await runtime.aclose()


def execute(kind, mode, out, i, port, xid):
    pre = now()
    args = {"stdin": sp.PIPE, "stdout": sp.PIPE, "text": True}
    if mode in ("mini", "memory"):
        listing = json.loads(
            sp.check_output([BIN / "pilot-cli", "--local", "list_windows"])
        )
        (w,) = [
            w
            for w in listing["windows"]
            if w["xid"] == int(xid) and w["app"] == "FixtureApp"
        ]
        with sp.Popen(["mini71742/run", str(w["pid"])], **args) as p:
            if receive(p) != "READY":
                raise RuntimeError("executor unavailable")
            start, data, turns, ok = asyncio.run(
                mini_task(port, FixtureBridge(p, w, out), kind, mode == "memory")
            )
    else:
        fields = FIELDS.get(kind, ["Search"])
        buttons = (
            ["Search", "Details", "Preview", "Finish"]
            if kind == "Wizard"
            else ["Apply" if kind in FIELDS else "Search"]
        )
        task = {
            "goal": goal(kind),
            "allow": {"set_text": sorted(fields), "invoke": sorted(buttons)},
            "expect": {"role": "label", "name": "Completed"},
        }
        request = {
            "op": "learn",
            "window": int(xid),
            "discover": True,
            "task": task,
            "role": "label",
            "anchor": fields[0],
        }
        with sp.Popen(
            [BIN / "pilot-resident", str(port), "coder390", "--write"], **args
        ) as p:

            def ask(req):
                print(json.dumps(req), file=p.stdin, flush=True)
                return json.loads(p.stdout.readline())

            start = now()
            ready = ask({"op": "prepare", "window": int(xid)})
            data = ask(request) if ready.get("ready") else ready
            data["elapsed_ms"] = round((now() - start) * 1000, 1)
            turns = data.get("requests")
            ok = data.get("ok", False)
    return start, round((start - pre) * 1000, 1), data, turns, ok


if __name__ == "__main__":
    root = Path(tempfile.mkdtemp(dir=".", prefix="mini-model-")).resolve()
    for i, kind in enumerate(sys.argv[2:] or ["Single", "Form", "Triple", "Wizard"]):
        out = root / kind
        out.mkdir()
        for mode in ["mini", "dp"] if i % 2 == 0 else ["dp", "mini"]:
            run(
                kind,
                mode,
                out,
                1 + i % 2,
                int(sys.argv[1]),
                Path("mini71742/FixtureApp.app").resolve(),
                executor=execute,
            )
