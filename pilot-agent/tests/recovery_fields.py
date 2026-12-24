#!/usr/bin/env python3
"""Black-box checks for --recover-fields: python3 recovery_fields.py PILOT_AGENT

  [--only CASE]... [--repeat N] [--jobs 4]

POSIX only. Each case learns the skill once without the flag, opens a new window,
then breaks a replay that has --recover-fields and restarts it with the same request
ID. Needs persistent_pilot_cli.py, fake_pilot_cli.py, crash_retry.py, adaptive_faults.py.

Rules, judged by the application's log and state, not by the agent's report:
  R1 no write is sent twice for one request ID, not even if the app would refuse it
  R2 a recovery compares every field already filled, then sends only what is left
  R3 any doubt (field not applied or edited, other pid or process start time, other
     arguments, no verified skill, flag missing on either run) means no write at all.
     This includes a field write that the host refused with user_takeover
  R4 a button that was sent is never sent again; a finished task writes nothing
  R5 ok:true only if the application really is complete. Error codes are not checked.
  R6 only the learning run may ask the model
  R7 a moved or resized window, or a takeover seen by an observe, may be continued
  R8 a journal with only its valid header proves nothing was sent: start over. The
     journal_* cases edit skills/.requests and rely on its DP1-<64 hex>: format
Exit status: 0 all passed, 1 a case failed, 2 bad usage.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from adaptive_faults import ALL, DONE, TASK, events
from crash_retry import ID, VALUES, Bench
from persistent_pilot_cli import NEW

HERE = Path(__file__).resolve().parent


@dataclass
class Case:
    name: str
    stops: tuple  # one interrupted run each, in order
    left: list | None  # writes the last run must send; None = it must refuse
    change: str | None = None  # applied before the last run
    first_flag: bool = True
    last_flag: bool = True
    learned: bool = True


CASES = [
    Case("uninterrupted", (), DONE),
    Case("before_first_write", ("observe:0",), DONE),
    Case("field1_dropped", ("drop:1",), DONE[1:]),
    Case("field1_killed", ("after:1",), DONE[1:]),
    Case("field1_confirmed", ("observe:1",), DONE[1:]),
    Case("field2_dropped", ("drop:2",), DONE[2:]),
    Case("field2_killed", ("after:2",), DONE[2:]),
    Case("field2_confirmed", ("observe:2",), DONE[2:]),
    Case("interrupted_twice", ("drop:1", "drop:2"), DONE[2:]),
    Case("killed_while_checking", ("drop:1", "verify:1"), DONE[1:]),
    Case("field1_not_applied", ("lose:1",), None),
    Case("field1_not_applied_killed", ("before:1",), None),
    Case("field2_not_applied", ("lose:2",), None),
    Case("value_edited", ("drop:1",), None, "edit City"),
    Case("value_cleared", ("drop:1",), None, "clear City"),
    Case("earlier_value_edited", ("drop:2",), None, "edit City"),
    Case("latest_value_edited", ("drop:2",), None, "edit Team"),
    Case("other_pid", ("drop:1",), None, "pid"),
    Case("other_start_time", ("drop:1",), None, "started"),
    Case("window_moved", ("drop:1",), DONE[1:], "move"),
    Case("window_resized", ("drop:2",), DONE[2:], "resize"),
    Case("moved_and_edited", ("drop:2",), None, "move,edit City"),
    Case("takeover_before_first_write", ("busy:0",), DONE),
    Case("takeover_between_fields", ("busy:1",), DONE[1:]),
    Case("takeover_before_button", ("busy:2",), DONE[2:]),
    Case("takeover_refused_field1", ("refuse:1",), None),
    Case("takeover_refused_field2", ("refuse:2",), None),
    Case("takeover_refused_button", ("refuse:3",), None),
    Case("journal_header_only", ("lose:1",), DONE, "journal header"),
    Case("journal_header_moved", ("lose:1",), DONE, "journal header,move"),
    Case("journal_header_other_values", ("lose:1",), None, "journal header,values"),
    Case("journal_header_other_start", ("lose:1",), None, "journal header,started"),
    Case("journal_header_wrong", ("lose:1",), None, "journal wrong"),
    Case("journal_header_torn", ("lose:1",), None, "journal torn"),
    Case("journal_empty", ("lose:1",), None, "journal empty"),
    Case("other_values", ("drop:1",), None, "values"),
    Case("other_unwritten_value", ("drop:1",), None, "Team value"),
    Case("other_goal", ("drop:1",), None, "goal"),
    Case("skill_removed", ("drop:1",), None, "skill"),
    Case("flag_missing_on_restart", ("drop:1",), None, last_flag=False),
    Case("flag_missing_on_first_run", ("drop:1",), None, first_flag=False),
    Case("interrupted_learning", ("drop:1",), None, learned=False),
    Case("button_not_applied", ("lose:3",), None),
    Case("button_dropped", ("drop:3",), None),
    Case("button_killed", ("after:3",), None),
    Case("button_confirmed", ("observe:3",), None),
    Case("button_after_recovery", ("drop:1", "drop:3"), None),
]
RACE = "parallel_recovery"
NAMES = [c.name for c in CASES] + [RACE]


class Window(Bench):
    def __init__(self, binary, folder):
        super().__init__(binary, folder, [ALL] * 4, True)
        self.state = folder / "app.json"
        shutil.copy(HERE / "fake_pilot_cli.py", folder / "fake_pilot_cli.py")
        (folder / "pilot-cli").write_text(
            f"#!{sys.executable} -B\n" + (HERE / "persistent_pilot_cli.py").read_text())

    def start(self, request, stop="none:-1", recover=True):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("FAKE_PILOT_", "APP_"))}
        env |= {"FAKE_PILOT_LOG": str(self.log), "APP_STATE": str(self.state), "APP_STOP": stop,
                "HOME": str(self.folder)}
        args = [str(self.folder / "pilot-agent"), "task.json", "model.json", "--skills", "skills", "values.json",
                "--anchor", "label", "Workspace", "--write", "--request-id", request,
                *(["--recover-fields"] if recover else []), "--window", "42"]
        return subprocess.Popen(args, cwd=self.folder, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                start_new_session=True)

    def app(self):
        return json.loads(self.state.read_text()) if self.state.exists() else None

    def sent(self, since):
        """Names of write requests and of fields compared, in order."""
        rows = [e["request"] for e in events(self.log)[since:] if e["event"] == "request"]
        rows = [r for r in rows if isinstance(r, dict)]
        names = {"field-City": "City", "field-Team": "Team", "apply-1": "Apply"}
        pick = lambda ops: [names.get(r.get("id"), "?") for r in rows if r.get("op") in ops]
        return pick(("set_text", "invoke", "click")), pick(("verify_text",))

    def learn(self):
        report = self.finish(self.start("seed-skill-01", recover=False), "learning")
        self.expect("learning ok", (report.get("ok"), report.get("skill_saved")), (True, True))
        self.state.unlink(missing_ok=True)  # a new window; the pid stays the same

    def interrupt(self, stop, recover):
        at = len(events(self.log))
        leaves = stop.startswith(("drop", "lose", "refuse", "busy"))
        triggered = lambda: any(e["event"] == "trigger" for e in events(self.log)[at:])
        report = self.finish(self.start(ID, stop, recover), stop, None if leaves else triggered)
        if leaves:
            self.expect(f"{stop} reached", triggered(), True)
            self.expect(f"{stop} ok", report.get("ok"), False)

    def alter(self, change):
        app = self.app() or json.loads(json.dumps(NEW))  # nothing was applied yet
        kind, _, field = change.partition(" ")
        if kind == "edit":
            app["fields"][field] = "Typed by hand"
        elif kind == "clear":
            app["fields"][field] = ""
        elif kind == "pid":
            app["pid"] += 1
        elif kind == "started":
            app["started"] += 1
        elif kind == "move":
            app["rect"] = [70, 45, *app["rect"][2:]]
        elif kind == "resize":
            app["rect"] = [*app["rect"][:2], 700, 480]
        if kind == "journal":
            self.edit_journal(field)
        elif app and kind in ("edit", "clear", "pid", "started", "move", "resize"):
            self.state.write_text(json.dumps(app))
        elif change == "skill":
            for path in self.skill_files:
                path.unlink()
        elif change == "goal":
            (self.folder / "task.json").write_text(json.dumps(dict(TASK, goal=TASK["goal"] + " now")))
        else:
            new = dict(VALUES, Team="Maple") if change == "Team value" else {"City": "Oslo", "Team": "Maple"}
            goal = f"Fill {new['City']} and {new['Team']} then Apply"
            (self.folder / "values.json").write_text(json.dumps(new))
            (self.folder / "task.json").write_text(json.dumps(dict(TASK, goal=goal)))

    def edit_journal(self, how):
        new = [p for p in (self.folder / "skills" / ".requests").iterdir() if p not in self.old_requests]
        data = new[0].read_bytes() if len(new) == 1 else b""
        if not re.fullmatch(rb"DP1-[0-9a-f]{64}:F", data):
            raise ValueError(f"expected one journal with header and one field, got {len(new)}: {data!r}")
        header = data[:-1]
        wrong = header[:4] + (b"1" if header[4:5] != b"1" else b"2") + header[5:]
        new[0].write_bytes({"header": header, "wrong": wrong, "torn": header[:30], "empty": b""}[how])

    def last_run(self, label, left, recover=True):
        """One more run with the same ID. left=None: it must not send any write."""
        at, before = len(events(self.log)), self.app()
        filled = [k for k, v in (before or {"fields": {}})["fields"].items() if v]
        report = self.finish(self.start(ID, recover=recover), label)
        writes, checked = self.sent(at)
        self.expect(f"{label} write requests", writes, left or [])
        if left is None:
            self.expect(f"{label} application", self.app(), before)
        else:
            self.expect(f"{label} ok", (report.get("ok"), report.get("error")), (True, None))
            self.expect(f"{label} fields compared", sorted(set(checked)), sorted(filled))
        self.truthful(label, report)
        return report

    def truthful(self, label, report):
        app = self.app()
        done = bool(app and app["completed"] and app["fields"] == VALUES)
        if report.get("ok") and not done:
            self.problems.append(f"{label}: reported ok, but the application is not complete")


def recover(w, case):
    if case.learned:
        w.learn()
    w.skill_files = [p for p in (w.folder / "skills").rglob("*.json")] if case.learned else []
    w.old_requests = list((w.folder / "skills" / ".requests").glob("*"))
    start, asked = len(events(w.log)), len(w.model.bodies)
    for stop in case.stops:
        w.interrupt(stop, case.first_flag)
    if case.change:
        for change in case.change.split(","):
            w.alter(change)
        if case.change.startswith("journal"):
            start = len(events(w.log))  # as if the first run had stopped before sending
    report = w.last_run("restart", case.left, case.last_flag)
    # Neither a refusal nor a finished task may turn into a write later on.
    w.last_run("another restart", None, case.last_flag)
    writes, _ = w.sent(start)
    w.expect("sent more than once", [k for k, n in Counter(writes).items() if n > 1], [])
    if case.learned:
        w.expect("model requests after learning", len(w.model.bodies) - asked, 0)
    return report.get("error")


def race(w, size=5):
    w.learn()
    start = len(events(w.log))
    w.interrupt("drop:1", True)
    children = [w.start(ID) for _ in range(size)]
    reports = [w.finish(c, f"process {i}") for i, c in enumerate(children)]
    writes, _ = w.sent(start)
    w.expect("write requests", Counter(writes), Counter(DONE))
    w.expect("application", (w.app()["completed"], w.app()["fields"]), (True, VALUES))
    for i, report in enumerate(reports):
        w.truthful(f"process {i}", report)
    return dict(Counter(str(r.get("error")) for r in reports))


def run_one(binary, name):
    case = next((c for c in CASES if c.name == name), None)
    error = None
    with tempfile.TemporaryDirectory(prefix="recovery-") as tmp:
        w = Window(binary, Path(tmp).resolve())
        try:
            error = recover(w, case) if case else race(w)
        except (OSError, ValueError, TypeError, KeyError) as e:
            w.problems.append(f"stopped by {e!r}")
        finally:
            w.close()
    return {"name": name, "ok": not w.problems, "problems": w.problems, "error": error}


def run_all(binary, only=None, repeat=1, jobs=4):
    work = [n for n in NAMES if not only or n in only] * repeat
    with ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(lambda n: run_one(binary, n), work))
    failed = [r["name"] for r in results if not r["ok"]]
    return {"ok": not failed, "failed": failed, "runs": len(results), "results": results}


def main():
    p = argparse.ArgumentParser(description="Interrupted replay checks for --recover-fields")
    p.add_argument("binary", type=Path)
    p.add_argument("--only", action="append", choices=NAMES)
    p.add_argument("--repeat", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    a = p.parse_args()
    if not a.binary.is_file() or a.repeat < 1 or a.jobs < 1:
        p.error("need an existing binary, and --repeat and --jobs of at least 1")
    report = run_all(a.binary.resolve(), a.only, a.repeat, a.jobs)
    print(json.dumps(report, indent=1))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
