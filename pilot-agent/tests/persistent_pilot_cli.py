#!/usr/bin/env python3
"""fake_pilot_cli.py with an application that survives restarts of the CLI.

Copy it as "pilot-cli" next to fake_pilot_cli.py. Fields, completion, window pid, process
start time and rect, and the number of applied writes live in APP_STATE (JSON);
delete it for a new window.

Extra operation: {"op":"verify_text","frame","id","value"} compares a filled field.
A match replies {"ok":true,"verified":true}, anything else stale_controls. It never
writes, but it uses up the frame: observe again before the next operation.

APP_STOP=KIND:N, where N counts writes applied since the window was opened:
  observe:N  the first observe after N writes never replies
  before:N   write N arrives, is not applied, no reply        lose:N  same, then exit
  after:N    write N is applied, no reply                     drop:N  same, then exit
  verify:N   the first verify_text after N writes never replies
  refuse:N   write N is not applied and replies user_takeover; the session is over
  busy:N     the first observe after N writes does the same
"""
import fcntl
import json
import os
import sys
from pathlib import Path

import fake_pilot_cli
from fake_pilot_cli import Fake, Refused

NEW = {"fields": {"City": "", "Team": ""}, "completed": False, "dispatches": 0, "pid": 4242,
       "started": 123456, "rect": [0, 0, 540, 360]}


class Persistent(Fake):
    def __init__(self, argv, env):
        super().__init__(argv, env)
        self.path = Path(env["APP_STATE"])
        self.kind, _, number = env.get("APP_STOP", "none:-1").partition(":")
        self.number = int(number)
        self.lock = open(self.path.with_suffix(".lock"), "a")

    def handle(self, request):
        # One operation at a time, as in one real window. A hang lets go of the lock.
        fcntl.flock(self.lock, fcntl.LOCK_EX)
        try:
            state = json.loads(self.path.read_text()) if self.path.exists() else NEW
            self.fields, self.completed = dict(state["fields"]), state["completed"]
            self.dispatches = state["dispatches"]
            self.window = {k: state[k] for k in ("pid", "started", "rect")}
            return super().handle(request) if request.get("op") != "verify_text" else self.verify(request)
        finally:
            fcntl.flock(self.lock, fcntl.LOCK_UN)

    def save(self):
        temp = self.path.with_suffix(f".{os.getpid()}")
        temp.write_text(json.dumps({"fields": self.fields, "completed": self.completed,
                                    "dispatches": self.dispatches, **self.window}))
        temp.replace(self.path)

    def stop(self, leave=False):
        fcntl.flock(self.lock, fcntl.LOCK_UN)
        if leave:
            self.log("trigger", scenario=self.kind)
            self.leave("dropped")
        self.hang()

    def takeover(self):
        self.log("trigger", scenario=self.kind)
        self.lease, self.stopped = None, True
        raise Refused("user_takeover")

    def observe(self, request):
        if self.kind == "busy" and self.dispatches == self.number:
            self.takeover()
        if self.kind == "observe" and self.dispatches == self.number:
            self.stop()
        fake_pilot_cli.WINDOW.update(pid=self.window["pid"], process_started=self.window["started"],
                                     rect=self.window["rect"])
        return super().observe(request)

    def dispatch(self, request):
        due = self.dispatches + 1 == self.number
        if due and self.kind in ("before", "lose"):
            self.stop(self.kind == "lose")
        if due and self.kind == "refuse":
            self.takeover()
        reply = super().dispatch(request)
        self.save()
        if due and self.kind in ("after", "drop"):
            self.stop(self.kind == "drop")
        return reply

    def verify(self, request):
        if self.stopped:
            raise Refused("stopped")
        if self.kind == "verify" and self.dispatches == self.number:
            self.stop()
        if self.lease is None or request.get("frame") != self.lease[0]:
            raise Refused("expired_frame")
        target = self.lease[1].get(request.get("id"))
        self.lease = None
        value = request.get("value")
        if target is None or target["name"] not in self.fields or not isinstance(value, str) or not value:
            raise Refused("invalid_action")
        if self.fields[target["name"]] != value:
            raise Refused("stale_controls")
        return {"ok": True, "verified": True}


if __name__ == "__main__":
    Persistent(sys.argv[1:], os.environ).serve()
