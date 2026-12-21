"""Run upstream Freefall Brain against the same isolated MCP Office fixture."""

import asyncio
import base64
import io
import json
import os
import time

from desktop_agent import translate
from freefall.act.events import HeldState
from freefall.act.executor import ExecResult
from freefall.brain import Brain, BrainConfig
from freefall.capture.ring import FrameRing
from freefall.clock import SessionClock
from freefall.decide.local import LocalDecider
from freefall.providers.openai_compatible import OpenAICompatibleProvider
from freefall.safety.gate import SafetyGate
from freefall.safety.killswitch import KillSwitch
from freefall.types import DisplayGeometry, Frame
from PIL import Image


class Provider(OpenAICompatibleProvider):
    def payload(self, *args, **kwargs):
        data = super().payload(*args, **kwargs)
        data.update(temperature=0, chat_template_kwargs={"enable_thinking": False})
        return data


class Office:
    def __init__(self, session, clock, folder, trace):
        self.session = session
        self.clock = clock
        self.folder = folder
        self.trace = trace
        self.ring = FrameRing()
        self.held = HeldState()
        self.killswitch = KillSwitch()
        self.previous = None

    def release_all(self):
        return []

    async def update(self, r=None):
        if r is None:
            r = await self.session.call_tool("observe", {})
        if r.isError:
            raise RuntimeError(r.content[0].text)
        self.meta = r.structuredContent
        png = base64.b64decode(r.content[1].data)
        (self.folder / f"{len(self.trace):02}.png").write_bytes(png)
        b = io.BytesIO()
        with Image.open(io.BytesIO(png)) as im:
            im.convert("RGB").save(b, "JPEG", quality=95)
        self.ring.push(
            Frame(
                b.getvalue(),
                1024,
                768,
                self.clock.now(),
                display=DisplayGeometry(1, 0, 0, 1024, 768, 1),
                changed=png != self.previous,
            )
        )
        self.previous = png

    def action(self, c):
        a = c.args
        if c.verb == "press":
            keys = "+".join(a["keys"])
            if keys == "option+tab":
                return [
                    "focus",
                    "Writer" if self.meta["window"].endswith("Calc") else "Calc",
                ]
            key = {
                "control+s": "ctrl+s",
                "control+a": "ctrl+a",
                "control+z": "ctrl+z",
                "return": "Enter",
                "esc": "Escape",
                "escape": "Escape",
                "tab": "Tab",
                "left": "Left",
                "right": "Right",
                "up": "Up",
                "down": "Down",
                "backspace": "BackSpace",
            }.get(keys)
            if key:
                return ["key", key]
        if c.verb == "type":
            return ["type", a["text"]]
        if c.verb == "click" and a["button"] == "left" and a["count"] == 1:
            return ["click", int(a["x"]), int(a["y"])]
        return None

    async def execute(self, cmd, frame):
        res = ExecResult(cmd)
        entry = {
            "response": cmd.raw,
            "window": self.meta["window"],
            "at": round(self.clock.now() * 1000),
        }
        self.trace.append(entry)
        if self.killswitch.stopped or len(self.trace) > 30:
            res.error = "stopped"
        elif cmd.verb in ("note", "say", "done", "task", "inspect"):
            res.posted_t = self.clock.now()
        elif cmd.verb == "move" and os.environ.get("MATCH_MOVE") == "1":
            from video_stream import private_display

            x, y = int(cmd.args["x"]), int(cmd.args["y"])
            if not (0 <= x < 1024 and 0 <= y < 768):
                res.error = "out of bounds"
            else:
                private_display()
                res.posted_t = self.clock.now()
                move = await asyncio.create_subprocess_exec(
                    "xdotool", "mousemove", str(x), str(y)
                )
                res.injected = await move.wait() == 0
                if not res.injected:
                    res.error = "pointer move failed"
                await self.update()
        elif cmd.verb == "wait":
            await asyncio.sleep(cmd.args["ms"] / 1000)
            if os.environ.get("runner") in ("tests/web/run.py", "tests/web/sites.py"):
                await self.update()
        elif cmd.verb in ("el_press", "el_type", "el_focus") and hasattr(
            self.session, "element"
        ):
            res.posted_t = self.clock.now()
            try:
                r = await self.session.element(
                    cmd.args["element"], cmd.args.get("text"), self.meta["frame_id"]
                )
                if r.isError:
                    res.error = json.loads(r.content[0].text)["error"]
                    await self.update()
                else:
                    res.injected = True
                    await self.update(r)
            except ValueError as exc:
                res.error = str(exc)
                await self.update()
        elif action := self.action(cmd):
            tool, args = translate(action, self.meta["frame_id"])
            res.posted_t = self.clock.now()
            r = await self.session.call_tool(tool, args)
            if r.isError:
                res.error = json.loads(r.content[0].text)["error"]
                await self.update()
            else:
                res.injected = True
                await self.update(r)
        else:
            res.error = "unsupported by Office fixture"
        entry.update(error=res.error, ms=round(self.clock.now() * 1000) - entry["at"])
        print(entry, flush=True)
        return res


async def trial(session, goal, folder, result, port):
    clock = SessionClock()
    sink = Office(session, clock, folder, result["steps"])
    decider = LocalDecider()
    provider = Provider("coder390", None, f"http://127.0.0.1:{port}/v1", vendor="vllm")
    brain = Brain(
        provider=provider,
        decider=decider,
        ring=sink.ring,
        executor=sink,
        clock=clock,
        gate=SafetyGate(decider, live=True, platform="linux"),
        config=BrainConfig(
            platform="linux", dry_run=False, max_turns=18, max_seconds=75, draw=False
        ),
    )
    if hasattr(session, "wait_for"):
        brain.elements = session
    t = time.monotonic()
    async with asyncio.timeout(75):
        await sink.update()
        outcome = await brain.run(goal)
    result.update(
        elapsed_ms=round((time.monotonic() - t) * 1000),
        status=outcome.status,
        turns=outcome.turns,
        model_error=outcome.error,
    )
    print(outcome.status, outcome.error, result["elapsed_ms"], flush=True)
