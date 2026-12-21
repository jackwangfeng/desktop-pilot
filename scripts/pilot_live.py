"""Window viewer and single-writer human / model controller."""

import argparse
import asyncio
import time
import tkinter as tk
from contextlib import suppress

import httpx
from live_channel import Remote
from live_decision import decide
from pilot_view import Viewer


class Pilot:
    def __init__(self, root, remote, port, goal):
        self.root = root
        self.remote = remote
        self.port = port
        self.goal = goal
        self.closed = False
        self.epoch = 0
        self.owner = "human"
        self.state = None
        self.pending = None
        self.history = []
        self.events = []
        self.model = None
        self.on_frame = None
        self.view = Viewer(root, self.change, self.human)
        root.protocol("WM_DELETE_WINDOW", self.close)
        root.bind("<Control-q>", lambda _: self.close())

    def close(self):
        self.closed = True

    def log(self, event, **fields):
        row = {"event": event, "epoch": self.epoch, "owner": self.owner, **fields}
        self.events.append(row)
        print(row, flush=True)

    def change(self, owner):
        self.epoch += 1
        self.pending = None
        self.history = []
        self.owner = owner
        self.log("change")
        if owner == "ai" and (not self.port or not self.goal):
            self.view.set_owner("human")
            self.view.status("AI needs a local model port and a task.")
            return
        self.view.status(
            "Manual control ready" if owner == "human" else "Reading image and controls"
        )

    def human(self, key, op, value):
        if self.owner == "human" and self.state and not self.pending:
            self.pending = (
                self.epoch,
                self.state["frame"],
                {"id": key, "op": op, "value": value},
            )

    async def think(self, image, state, epoch):
        self.log("inference", seq=self.stats["seq"])
        self.view.status("AI is reading the window and controls")
        try:
            action = await decide(
                self.port, image, state, self.goal, list(self.history)
            )
        except (httpx.HTTPError, ValueError, KeyError, IndexError, TypeError) as exc:
            self.log("model_error", reason=type(exc).__name__)
            if epoch == self.epoch:
                self.view.set_owner("human")
                self.view.status("Could not decide. Please review.")
            return
        if self.epoch != epoch or self.owner != "ai" or self.closed:
            self.log("discard_after_takeover")
            return
        self.pending = (epoch, state["frame"], action)

    async def execute(self):
        epoch, frame, action = self.pending
        self.pending = None
        if epoch != self.epoch or self.closed:
            return
        if self.remote.preview or frame != self.state["frame"]:
            self.log("stale_decision")
            self.view.set_owner("human")
            self.view.status("Window changed. Check before retrying.")
            return
        if action["op"] == "done":
            self.log("model_done")
            self.view.set_owner("human")
            self.view.status("AI finished. Review the result.")
            return
        if self.owner == "ai" and (len(self.history) >= 6 or action in self.history):
            self.view.set_owner("human")
            self.view.status("AI paused to avoid a repeated action.")
            return
        owner = self.owner
        result = await self.remote.act(frame, action)
        self.log("action", by=owner, op=action["op"], **result)
        if epoch != self.epoch:
            return
        if not result["ok"]:
            self.view.set_owner("human")
            self.view.status(result["error"])
            return
        self.history.append(action)
        self.view.status(
            "Text sent" if action["op"] == "set_text" else "Button activated"
        )
        await asyncio.sleep(0.22)

    async def pump(self):
        while not self.closed:
            self.root.update()
            await asyncio.sleep(0.012)

    async def run(self):
        ui = asyncio.create_task(self.pump())
        try:
            while not self.closed:
                if ui.done():
                    await ui
                start = time.monotonic()
                self.image, self.state, self.stats = await self.remote.observe()
                self.view.update_frame(self.image, self.state, self.stats)
                if self.on_frame:
                    self.on_frame(self.image, self.state, self.stats)
                if self.model and self.model.done():
                    await self.model
                    self.model = None
                if self.pending:
                    await self.execute()
                elif (
                    self.owner == "ai"
                    and not self.model
                    and not self.closed
                    and not self.remote.preview
                ):
                    self.model = asyncio.create_task(
                        self.think(self.image, self.state, self.epoch)
                    )
                period = 1 / 30 if self.remote.preview else 0.12
                await asyncio.sleep(max(0.002, period - (time.monotonic() - start)))
        finally:
            for task in (ui, self.model):
                if task:
                    task.cancel()
                    with suppress(asyncio.CancelledError):
                        await task
            self.remote.writer.close()
            self.root.destroy()


async def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("socket")
    p.add_argument("--port", type=int, help="localhost coder390 endpoint port")
    p.add_argument(
        "--goal",
        help="Task for AI mode. F8 shares the selected window with this model.",
    )
    p.add_argument(
        "--lossless", action="store_true", help="Only request exact PNG updates"
    )
    a = p.parse_args()
    remote = await Remote.connect(a.socket)
    if not a.lossless:
        remote.codecs = remote.decoder.available()
    await Pilot(tk.Tk(), remote, a.port, a.goal).run()


if __name__ == "__main__":
    asyncio.run(main())
