#!/usr/bin/env python3
"""Scripted stand-in for pilot-cli. Copy it next to pilot-agent as "pilot-cli", chmod +x.

Window 42: empty fields City and Team, button Apply, label Workspace. Apply always
reveals the label Completed and removes the button, even if a field is empty or
wrong: check "fields" in the log. Controls only, no images. "quit" or EOF ends it.

Environment
  FAKE_PILOT_SCENARIO     see below, default normal
  FAKE_PILOT_AT           which observe (default 2) or dispatch (default 1) triggers it.
                          Every observe counts, polls and receipt reads included.
  FAKE_PILOT_LOG          JSONL file, appended; default pilot-cli.jsonl beside this file
  FAKE_PILOT_MAX_SECONDS  a hang gives up after this long, default 30, exit code 3

Scenarios, by observe number
  hang_observe      no reply to that observe; quit and EOF are ignored from then on
  unstable_once     that observe fails with unstable_window, later ones work
  unstable_always   that observe and all later ones fail with unstable_window
  screen_change     from that observe on, an extra label Notice is shown
  same_name_new_id  from that observe on, Apply has another id; all else is equal
  label_ticks       a label Clock differs in every observe; FAKE_PILOT_AT is unused
Scenarios, by dispatch number (the action has been applied in both)
  hang_dispatch     no reply to that dispatch
  drop_dispatch     exits without a reply to that dispatch

Log events, each with pid and ms (monotonic clock, shared by processes on one host)
  start     argv, scenario, at
  request   request
  applied   op, name, id, dispatch (its number), observes (count so far), fields
  reply     reply
  trigger   scenario
  exit      reason: quit, eof, dropped or hang_limit. Missing if the process was killed.
Dispatched actions are the "applied" events; refused ones only have request and reply.
"""

import json
import os
import sys
import time
from pathlib import Path

BY_OBSERVE = {
    "hang_observe",
    "unstable_once",
    "unstable_always",
    "screen_change",
    "same_name_new_id",
    "label_ticks",
}
BY_DISPATCH = {"hang_dispatch", "drop_dispatch"}
WINDOW = {"xid": 42, "pid": 4242, "title": "FixtureApp", "rect": [0, 0, 540, 360]}


class Refused(Exception):
    pass


class Fake:
    def __init__(self, argv, env):
        self.scenario = env.get("FAKE_PILOT_SCENARIO") or "normal"
        if self.scenario not in BY_OBSERVE | BY_DISPATCH | {"normal"}:
            sys.exit(f"unknown FAKE_PILOT_SCENARIO: {self.scenario}")
        self.at = int(env.get("FAKE_PILOT_AT") or (1 if self.scenario in BY_DISPATCH else 2))
        self.limit = float(env.get("FAKE_PILOT_MAX_SECONDS") or 30)
        if self.at < 1 or self.limit <= 0:
            sys.exit("FAKE_PILOT_AT and FAKE_PILOT_MAX_SECONDS must be positive")
        path = env.get("FAKE_PILOT_LOG") or Path(__file__).with_name("pilot-cli.jsonl")
        self.file = open(path, "a", encoding="utf-8")
        self.window_ok = argv[:2] == ["--local", "42"] and argv[-1:] == ["session"]
        self.writable = "--write" in argv
        self.fields = {"City": "", "Team": ""}
        self.completed = self.stopped = False
        self.observes = self.dispatches = 0
        self.lease = None
        self.log("start", argv=argv, scenario=self.scenario, at=self.at)

    def log(self, event, **data):
        row = {"event": event, "pid": os.getpid(), "ms": round(time.monotonic() * 1000, 1)}
        self.file.write(json.dumps({**row, **data}) + "\n")
        self.file.flush()

    def leave(self, reason, code=0):
        self.log("exit", reason=reason)
        sys.exit(code)

    def hang(self):
        self.log("trigger", scenario=self.scenario)
        time.sleep(self.limit)
        self.leave("hang_limit", 3)

    def controls(self):
        late = self.observes >= self.at
        rows = [("label-workspace", "Workspace", "label", [], [25, 315, 300, 25])]
        for i, name in enumerate(self.fields):
            rows.append((f"field-{name}", name, "text", ["set_text"], [155, 60 + 65 * i, 270, 30]))
        if self.completed:
            rows.append(("label-done", "Completed", "label", [], [25, 290, 400, 30]))
        else:
            moved = late and self.scenario == "same_name_new_id"
            rows.append(
                ("apply-2" if moved else "apply-1", "Apply", "push-button", ["invoke"], [25, 210, 175, 40])
            )
        if late and self.scenario == "screen_change":
            rows.append(("label-notice", "Notice", "label", [], [300, 20, 200, 25]))
        if self.scenario == "label_ticks":
            rows.append(("label-clock", f"Clock {self.observes}", "label", [], [300, 20, 200, 25]))
        keys = ("id", "name", "role", "actions", "rect")
        return [{**dict(zip(keys, row)), "enabled": True} for row in rows]

    def observe(self, request):
        self.observes += 1
        self.lease = None
        if request.get("controls_only") is not True:
            raise Refused("invalid_action")
        if self.scenario == "hang_observe" and self.observes == self.at:
            self.hang()
        if (self.scenario == "unstable_once" and self.observes == self.at) or (
            self.scenario == "unstable_always" and self.observes >= self.at
        ):
            raise Refused("unstable_window")
        controls = self.controls()
        frame = f"frame-{self.observes}"
        self.lease = (frame, {c["id"]: c for c in controls})
        return {"ok": True, "frame": frame, "window": WINDOW, "controls": controls}

    def dispatch(self, request):
        # One use per frame, and only the newest frame, as with the real host.
        lease, self.lease = self.lease, None
        if not self.writable:
            raise Refused("read_only")
        if lease is None or request.get("frame") != lease[0]:
            raise Refused("expired_frame")
        target = lease[1].get(request.get("id"))
        op, value = request["op"], request.get("value")
        if target is None or op not in target["actions"]:
            raise Refused("invalid_action")
        name = target["name"]
        if op == "set_text":
            if not isinstance(value, str) or not value:
                raise Refused("invalid_action")
            if self.fields[name]:
                raise Refused("stale_controls")
            self.fields[name] = value
        else:
            self.completed = True
        self.dispatches += 1
        self.log(
            "applied",
            op=op,
            name=name,
            id=target["id"],
            dispatch=self.dispatches,
            observes=self.observes,
            fields=self.fields,
        )
        if self.dispatches == self.at and self.scenario in BY_DISPATCH:
            if self.scenario == "hang_dispatch":
                self.hang()
            self.log("trigger", scenario=self.scenario)
            self.leave("dropped")
        return {"ok": True}

    def handle(self, request):
        op = request.get("op")
        if not self.window_ok:
            raise Refused("window_unavailable")
        if self.stopped:
            raise Refused("stopped")
        if op == "observe":
            return self.observe(request)
        if op in ("set_text", "invoke"):
            return self.dispatch(request)
        if op == "handoff":
            self.stopped = True
            return {"ok": True}
        raise Refused("invalid_action")

    def serve(self):
        for line in iter(sys.stdin.readline, ""):
            if line.strip() == "quit":
                self.leave("quit")
            try:
                request = json.loads(line)
                if not isinstance(request, dict):
                    raise ValueError
            except ValueError:
                request, reply = line, {"ok": False, "error": "invalid_action"}
                self.log("request", request=request)
            else:
                self.log("request", request=request)
                try:
                    reply = self.handle(request)
                except Refused as error:
                    reply = {"ok": False, "error": str(error)}
            self.log("reply", reply=reply)
            print(json.dumps(reply), flush=True)
        self.leave("eof")


if __name__ == "__main__":
    Fake(sys.argv[1:], os.environ).serve()
