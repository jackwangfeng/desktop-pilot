#!/usr/bin/env python3
"""Kill pilot-agent, restart it with the same --request-id, count submissions.

usage: crash_retry.py PILOT_AGENT [--only CASE]... [--repeat N] [--jobs 4] [--no-memory]

POSIX only. Uses fake_pilot_cli.py and a loopback model in temporary folders. The
agent gets SIGKILL at a known point, then its process group is removed. Two more
runs use the same request ID. Rule under test: before the first write is sent
the ID may be retried; from then on every retry says duplicate_request, reads no
model, writes nothing and does not continue the task.

Counts come from the fake application's own log, never from the agent's report:
  submits   times Apply was applied, over all runs with that request ID
  repeated  writes, fields included, that were applied more than once
  missed    1 if Apply was never applied. Expected when a write was already
            sent before the crash: the task then needs a person, not a retry.
Exit status: 0 all passed, 1 a case failed, 2 bad usage.
"""
import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from adaptive_faults import ALL, DONE, TASK, Model, events, wait_until

HERE = Path(__file__).resolve().parent
VALUES = {"City": "Rome", "Team": "Hazel"}
ID = "crash-retry-01"

# observe:N hangs the first observe after N writes. before:N receives write N but
# never applies it. after:N applies it but never replies. drop:N applies and exits.
CLI = f'''#!{sys.executable} -B
import os, sys
sys.path.insert(0, {str(HERE)!r})
from fake_pilot_cli import Fake
class Stopping(Fake):
    kind, _, number = os.environ.get("CRASH_STOP", "none:0").partition(":")
    def observe(self, request):
        if self.kind == "observe" and self.dispatches == int(self.number): self.hang()
        return super().observe(request)
    def dispatch(self, request):
        due = self.dispatches + 1 == int(self.number)
        if self.kind == "before" and due: self.hang()
        reply = super().dispatch(request)
        if self.kind == "after" and due: self.hang()
        if self.kind == "drop" and due: self.leave("dropped")
        return reply
Stopping(sys.argv[1:], os.environ).serve()
'''


@dataclass
class Case:
    name: str
    phase: str
    stop: str = "none:0"
    first: tuple = ()  # writes the first run gets applied
    retry: bool = False  # the same ID may still be used
    kill: str | None = "trigger"  # or "request", or None when the run ends by itself
    error: str | None = None  # of a first run that ends by itself; "*" is any
    modes: tuple = ("learn", "replay")
    reply: list | None = None  # first model reply, if not the correct plan
    anchor: str = "Workspace"  # for the first run only


CASES = [
    Case("killed_first_observe", "before_dispatch", "observe:0", retry=True),
    Case("killed_model_wait", "before_dispatch", retry=True, kill="request", modes=("learn",),
         reply=[25, *ALL]),
    Case("missing_anchor", "before_dispatch", retry=True, kill=None, error="*", anchor="Missing"),
    Case("bad_model_reply", "before_dispatch", retry=True, kill=None, error="*", modes=("learn",),
         reply=[{"op": "nonsense"}]),
    Case("killed_field_not_applied", "before_receipt", "before:1"),
    Case("killed_field_applied", "before_receipt", "after:1", tuple(DONE[:1])),
    Case("killed_button_not_applied", "before_receipt", "before:3", tuple(DONE[:2])),
    Case("killed_button_applied", "before_receipt", "after:3", tuple(DONE)),
    Case("dropped_field", "before_receipt", "drop:1", tuple(DONE[:1]), kill=None, error="outcome_unknown"),
    Case("dropped_button", "before_receipt", "drop:3", tuple(DONE), kill=None, error="outcome_unknown"),
    Case("killed_field_receipt", "after_receipt", "observe:1", tuple(DONE[:1])),
    Case("killed_button_receipt", "after_receipt", "observe:3", tuple(DONE)),
    Case("finished", "after_receipt", first=tuple(DONE), kill=None),
]
RACE = "parallel_same_id"
NAMES = [c.name for c in CASES] + [RACE]


class Bench:
    def __init__(self, binary, folder, replies, memory):
        self.folder, self.memory, self.problems = folder, memory, []
        self.log = folder / "pilot-cli.jsonl"
        shutil.copy(binary, folder / "pilot-agent")
        (folder / "pilot-cli").write_text(CLI)
        for name in ("pilot-agent", "pilot-cli"):
            (folder / name).chmod(0o700)
        self.model = Model(replies)
        threading.Thread(target=self.model.serve_forever, args=(0.02,), daemon=True).start()
        port = self.model.server_address[1]
        for name, data in (("task", TASK), ("values", VALUES),
                           ("model", {"provider": "adaptive", "port": port, "model": "mock"})):
            (folder / f"{name}.json").write_text(json.dumps(data))

    def close(self):
        self.model.stop.set()
        self.model.shutdown()
        self.model.server_close()

    def expect(self, what, got, want):
        if got != want:
            self.problems.append(f"{what}: got {got!r}, expected {want!r}")

    def applied(self, since=0):
        return [e for e in events(self.log)[since:] if e["event"] == "applied"]

    def start(self, request, stop="none:0", anchor="Workspace"):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("FAKE_PILOT_", "CRASH_"))}
        env |= {"FAKE_PILOT_LOG": str(self.log), "CRASH_STOP": stop, "HOME": str(self.folder)}
        args = [str(self.folder / "pilot-agent"), *(["--memory", "db"] if self.memory else []),
                "task.json", "model.json", "--skills", "skills", "values.json", "--anchor", "label", anchor,
                "--write", "--request-id", request, "--window", "42"]
        return subprocess.Popen(args, cwd=self.folder, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                start_new_session=True)

    def finish(self, child, label, kill_when=None):
        """Reply of a run that ends by itself, or None after SIGKILL."""
        killed = False
        try:
            if kill_when:
                wait_until(lambda: kill_when() or child.poll() is not None, 10)
                if child.poll() is None and kill_when():
                    child.kill()
                    killed = True
                else:
                    self.problems.append(f"{label}: the moment to kill never came")
            try:
                child.wait(timeout=20)
            except subprocess.TimeoutExpired:
                self.problems.append(f"{label}: agent did not exit")
        finally:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            out, err = child.communicate()
        if killed:
            self.expect(f"{label} exit code", child.returncode, -signal.SIGKILL)
            return None
        try:
            report = json.loads(out.splitlines()[-1])
            self.expect(f"{label} exit code", child.returncode, 0 if report.get("ok") else 1)
            return report
        except (IndexError, ValueError):
            self.problems.append(f"{label}: no JSON report, stdout {out[-200:]!r}, stderr {err[-200:]!r}")
            return {}

    def check_run(self, label, report, before, ok, error, writes, requests):
        self.expect(f"{label} ok", report.get("ok"), ok)
        if error != "*":
            self.expect(f"{label} error", report.get("error"), error)
        rows = self.applied(before[0])
        self.expect(f"{label} writes", [e["name"] for e in rows], list(writes))
        self.expect(f"{label} model requests", len(self.model.bodies) - before[1], requests)
        if ok and rows:
            self.expect(f"{label} fields", rows[-1]["fields"], VALUES)

    def mark(self):
        return len(events(self.log)), len(self.model.bodies)

    def seed(self):
        """Save the skill under another request ID, so later runs can replay it."""
        at = self.mark()
        report = self.finish(self.start("seed-skill-01"), "seed")
        self.check_run("seed", report, at, True, None, DONE, 1)
        self.expect("seed skill_saved", report.get("skill_saved"), True)


def tally(bench, start):
    counts = Counter(e["name"] for e in bench.applied(start))
    return {"submits": counts["Apply"], "repeated": sum(n - 1 for n in counts.values()),
            "missed": int(counts["Apply"] == 0)}


def crash(bench, case, mode):
    learning = int(mode == "learn")
    start = bench.mark()
    ready = {"trigger": lambda: any(e["event"] == "trigger" for e in events(bench.log)[start[0]:]),
             "request": lambda: len(bench.model.bodies) > start[1], None: None}[case.kill]
    report = bench.finish(bench.start(ID, case.stop, case.anchor), "first", ready)
    bench.expect("first writes", [e["name"] for e in bench.applied(start[0])], list(case.first))
    if case.kill is None and report is not None:
        bench.expect("first ok", report.get("ok"), case.error is None)
        if case.error != "*":
            bench.expect("first error", report.get("error"), case.error)
    for label, allowed in (("retry", case.retry), ("second retry", False)):
        at = bench.mark()
        report = bench.finish(bench.start(ID), label)
        if allowed:
            bench.check_run(label, report, at, True, None, DONE, learning)
            bench.expect(f"{label} mode", report.get("skill_mode"), mode)
        else:
            bench.check_run(label, report, at, False, "duplicate_request", [], 0)
    counts = tally(bench, start[0])
    submitted = int(case.retry or "Apply" in case.first)
    bench.expect("counts", counts, {"submits": submitted, "repeated": 0, "missed": 1 - submitted})
    # The refusal belongs to one ID, not to the task or to its skill.
    at = bench.mark()
    report = bench.finish(bench.start("another-task-01"), "new id")
    bench.expect("new id ok", report.get("ok"), True)
    bench.expect("new id writes", [e["name"] for e in bench.applied(at[0])], DONE)
    return counts


def race(bench, size=6):
    start = bench.mark()
    children = [bench.start(ID) for _ in range(size)]
    reports = [bench.finish(c, f"process {i}") for i, c in enumerate(children)]
    bench.expect("winners", sum(r.get("ok") is True for r in reports), 1)
    bench.expect("errors", Counter(r.get("error") for r in reports),
                 Counter({None: 1, "duplicate_request": size - 1}))
    rows = bench.applied(start[0])
    bench.expect("writes", [e["name"] for e in rows], DONE)
    bench.expect("writing processes", len({e["pid"] for e in rows}), 1)
    return tally(bench, start[0])


def run_one(binary, name, mode, memory=True):
    case = next((c for c in CASES if c.name == name), None)
    replies = [case.reply] if case and case.reply else []
    counts = None
    with tempfile.TemporaryDirectory(prefix="crash-retry-") as tmp:
        bench = Bench(binary, Path(tmp).resolve(), replies + [ALL] * 12, memory)
        try:
            if mode == "replay":
                bench.seed()
            counts = crash(bench, case, mode) if case else race(bench)
        except OSError as e:
            bench.problems.append(repr(e))
        finally:
            bench.close()
        return {"name": name, "phase": case.phase if case else "parallel", "mode": mode,
                "ok": not bench.problems, "problems": bench.problems, "counts": counts}


def run_all(binary, only=None, repeat=1, jobs=4, memory=True):
    work = [(c.name, m) for c in CASES for m in c.modes] + [(RACE, "learn"), (RACE, "replay")]
    work = [w for w in work if not only or w[0] in only] * repeat
    with ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(lambda w: run_one(binary, *w, memory), work))
    phases = {}
    for r in results:
        row = phases.setdefault(r["phase"], Counter(runs=0, passed=0, submits=0, repeated=0, missed=0))
        row.update(runs=1, passed=int(r["ok"]), **(r["counts"] or {}))
    failed = [f"{r['name']}/{r['mode']}" for r in results if not r["ok"]]
    return {"ok": not failed, "failed": failed, "phases": phases, "results": results}


def main():
    p = argparse.ArgumentParser(description="Crash and retry checks for --request-id")
    p.add_argument("binary", type=Path)
    p.add_argument("--only", action="append", choices=NAMES)
    p.add_argument("--repeat", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--no-memory", action="store_true", help="omit --memory db")
    a = p.parse_args()
    if not a.binary.is_file() or a.repeat < 1 or a.jobs < 1:
        p.error("need an existing binary, and --repeat and --jobs of at least 1")
    report = run_all(a.binary.resolve(), a.only, a.repeat, a.jobs, not a.no_memory)
    print(json.dumps(report, indent=1))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
