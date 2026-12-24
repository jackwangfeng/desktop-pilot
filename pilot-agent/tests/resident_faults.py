#!/usr/bin/env python3
"""End-to-end faults for pilot-resident --adaptive: python3 resident_faults.py PILOT_RESIDENT

Uses fake_pilot_cli.py and the loopback SSE server of adaptive_faults.py. Same options
(--only, --repeat, --cancel-ms, --work, --keep), JSON summary and exit codes. POSIX only.

Every learn is preceded by its own prepare. Values that are missing, empty or invalid
must be refused with one of REFUSED, before any model request and any dispatch. After
a refusal or failure the same process must still serve the next task.
"""

import argparse
import json
import os
import queue
import shutil
import signal
import subprocess as sp
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

from adaptive_faults import ALL, APPLY, CITY, TASK, TEAM, Model, events, group_alive, history, wait_until

REFUSED = ("invalid_skill_values", "skill_bindings_required")
GOOD = {"City": "Rome", "Team": "Hazel"}
OTHER = {"City": "Oslo", "Team": "Maple"}
REVIEW = {"op": "review"}


def fill(name, value):
    return {"op": "set_text", "name": name, "value": value}


@dataclass
class Learn:
    values: dict | None = field(default_factory=lambda: dict(GOOD))  # None = left out
    replies: list = field(default_factory=lambda: [ALL])  # one per expected request
    errors: tuple = ()  # empty = the task succeeds
    applied: list = field(default_factory=lambda: ["City", "Team", "Apply"])
    goal: str = TASK["goal"]


def refused(values):
    return Learn(values, [], REFUSED, [])


@dataclass
class Case:
    name: str
    tasks: list
    sigint: str | None = None  # after the tasks: "idle", "prepared" or "learning"


CASES = [
    Case("learn_once", [Learn()]),
    Case(
        "two_tasks_share_nothing",
        [
            Learn(),
            Learn(
                OTHER,
                [[fill("City", "Oslo"), fill("Team", "Maple"), APPLY]],
                goal="Fill Oslo and Maple then Apply",
            ),
        ],
    ),
    Case(
        "review_limit_is_per_task",
        [Learn(replies=[[REVIEW], [CITY], [REVIEW], [TEAM], [APPLY]]) for _ in range(2)],
    ),
    Case("values_missing", [refused(None), Learn()]),
    Case("values_empty", [refused({}), Learn()]),
    Case("value_for_unknown_field", [refused({**GOOD, "Password": "Rome"}), Learn()]),
    Case("value_not_in_goal", [refused({**GOOD, "Team": "Paris"}), Learn()]),
    Case("value_blank", [refused({**GOOD, "Team": " "}), Learn()]),
    Case("value_with_newline", [refused({**GOOD, "Team": "Hazel\n"}), Learn()]),
    Case(
        "fields_swapped",
        [Learn(replies=[[fill("City", "Hazel"), fill("Team", "Rome"), APPLY]], errors=("skill_value_mismatch",), applied=[]), Learn()],
    ),
    Case(
        "second_field_wrong",
        [Learn(replies=[[CITY, fill("Team", "Rome"), APPLY]], errors=("skill_value_mismatch",), applied=["City"]), Learn()],
    ),
    Case(
        "field_left_out",
        [Learn(replies=[[CITY, APPLY]], errors=("incomplete_skill",), applied=["City"]), Learn()],
    ),
    Case(
        "all_fields_left_out",
        [Learn(replies=[[APPLY]], errors=("incomplete_skill",), applied=[]), Learn()],
    ),
    Case("sigint_idle", [], "idle"),
    Case("sigint_idle_after_task", [Learn()], "idle"),
    Case("sigint_prepared", [], "prepared"),
    Case("sigint_learning", [], "learning"),
]


class Resident:
    def __init__(self, folder, port, env):
        self.child = sp.Popen(
            [folder / "pilot-resident", str(port), "mock", "--write", "--adaptive"],
            cwd=folder,
            env=env,
            stdin=sp.PIPE,
            stdout=sp.PIPE,
            stderr=sp.DEVNULL,
            text=True,
            start_new_session=True,
        )
        self.lines = queue.Queue()
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        for line in self.child.stdout:
            self.lines.put(line)

    def send(self, request):
        self.child.stdin.write(json.dumps(request) + "\n")
        self.child.stdin.flush()

    def receive(self, seconds=20):
        """Return the raw line and its JSON object."""
        try:
            line = self.lines.get(timeout=seconds)
        except queue.Empty:
            raise RuntimeError("no response") from None
        reply = json.loads(line)
        if not isinstance(reply, dict):
            raise RuntimeError("response is not an object")
        return line, reply

    def ask(self, request):
        self.send(request)
        return self.receive()


def learn_request(task):
    request = {
        "op": "learn",
        "window": 42,
        "task": {**TASK, "goal": task.goal},
        "role": "label",
        "anchor": "Workspace",
    }
    if task.values is not None:
        request["values"] = task.values
    return request


def run_case(case, binary, folder, cancel_limit=500):
    problems, outcomes = [], []

    def expect(what, got, want):
        if got != want:
            problems.append(f"{what}: got {got!r}, expected {want!r}")

    shutil.copy(binary, folder / "pilot-resident")
    shutil.copy(Path(__file__).with_name("fake_pilot_cli.py"), folder / "pilot-cli")
    for name in ("pilot-resident", "pilot-cli"):
        (folder / name).chmod(0o700)
    log = folder / "pilot-cli.jsonl"
    env = {k: v for k, v in os.environ.items() if not k.startswith("FAKE_PILOT_")}
    env["FAKE_PILOT_LOG"] = str(log)
    replies = [r for task in case.tasks for r in task.replies]
    if case.sigint == "learning":
        replies.append([3, *ALL])
    server = Model(replies)
    threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
    began = time.monotonic()
    resident = Resident(folder, server.server_address[1], env)
    child = resident.child
    exit_ms = None

    def prepare():
        _, reply = resident.ask({"op": "prepare", "window": 42})
        if reply.get("ready") is not True:
            raise RuntimeError(f"prepare failed: {reply.get('error')!r}")

    def learn(number, task):
        prepare()
        rows, bodies = len(events(log)), len(server.bodies)
        line, reply = resident.ask(learn_request(task))
        applied = [e for e in events(log)[rows:] if e["event"] == "applied"]
        sent = server.bodies[bodies:]
        names = [e["name"] for e in applied]
        what = f"task {number} "
        expect(what + "ok", reply.get("ok"), not task.errors)
        if task.errors:
            if reply.get("error") not in task.errors:
                problems.append(f"{what}error: got {reply.get('error')!r}, expected one of {task.errors}")
        else:
            expect(what + "error", reply.get("error"), None)
            if not isinstance(reply.get("skill"), dict):
                problems.append(what + "returned no skill")
        if reply.get("skill") and task.errors:
            problems.append(what + "failed but returned a skill")
        expect(what + "requests", len(sent), len(task.replies))
        expect(what + "applied", names, task.applied)
        if applied:
            wanted = {k: (task.values or {}).get(k) if k in task.applied else "" for k in GOOD}
            expect(what + "fields", applied[-1]["fields"], wanted)
        if sent:
            expect(what + "first history", history(sent[0]), [])
        for value in {*GOOD.values(), *OTHER.values()}:
            if value in line:
                problems.append(f"{what}response contains the field value {value!r}")
            if value not in task.goal and any(value in json.dumps(b) for b in sent):
                problems.append(f"{what}request contains {value!r} from another task")
        outcomes.append({"error": reply.get("error"), "requests": len(sent), "applied": names})

    try:
        # Also proves that the signal handler is installed before any SIGINT.
        _, reply = resident.ask({})
        expect("bad request", reply, {"ok": False, "error": "bad_request"})
        for number, task in enumerate(case.tasks, 1):
            learn(number, task)
        if case.sigint in ("prepared", "learning"):
            prepare()
        if case.sigint == "learning":
            count = len(server.bodies)
            resident.send(learn_request(Learn()))
            if not wait_until(lambda: len(server.bodies) > count, 10):
                raise RuntimeError("no model request to interrupt")
        elif case.sigint:
            time.sleep(0.1)  # let it block on stdin
        left = time.monotonic()
        if case.sigint:
            child.send_signal(signal.SIGINT)
        else:
            child.stdin.close()
        try:
            child.wait(timeout=5)
        except sp.TimeoutExpired:
            problems.append("still running 5 s after " + ("SIGINT" if case.sigint else "EOF"))
        exit_ms = round((time.monotonic() - left) * 1000, 1)
        if case.sigint and exit_ms > cancel_limit:
            problems.append(f"exit took {exit_ms} ms, limit {cancel_limit}")
        if not wait_until(lambda: not group_alive(child.pid), 0.2):
            problems.append("processes left behind")
        if case.sigint == "learning" and child.poll() is not None:
            expect("interrupted error", resident.receive(1)[1].get("error"), "cancelled")
        if case.sigint:
            tail = sum(len(t.applied) for t in case.tasks)
            expect("total applied", sum(e["event"] == "applied" for e in events(log)), tail)
    except (RuntimeError, ValueError, OSError) as error:
        problems.append(f"{type(error).__name__}: {error}")
    finally:
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        child.wait()
        resident.reader.join(2)
        try:
            child.stdin.close()
        except OSError:
            pass
        child.stdout.close()
        server.stop.set()
        server.shutdown()
        server.server_close()
    return {
        "name": case.name,
        "ok": not problems,
        "problems": problems,
        "tasks": outcomes,
        "exit_ms": exit_ms,
        "exit_code": child.returncode,
        "elapsed_ms": round((time.monotonic() - began) * 1000, 1),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description="Fault cases for pilot-resident --adaptive.")
    parser.add_argument("binary", type=Path)
    parser.add_argument("--only", action="append", choices=[c.name for c in CASES])
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--cancel-ms", type=float, default=500)
    parser.add_argument("--work", type=Path, default=Path.cwd())
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args(argv)
    if not args.binary.is_file() or args.repeat < 1:
        parser.error("need an existing binary and a positive --repeat")
    results = []
    for case in CASES:
        if args.only and case.name not in args.only:
            continue
        for _ in range(args.repeat):
            folder = Path(tempfile.mkdtemp(prefix=f"resident-{case.name}-", dir=args.work)).resolve()
            try:
                result = run_case(case, args.binary, folder, args.cancel_ms)
            finally:
                if not args.keep:
                    shutil.rmtree(folder)
            if args.keep:
                result["folder"] = str(folder)
            results.append(result)
    failed = [r["name"] for r in results if not r["ok"]]
    print(json.dumps({"ok": not failed, "failed": failed, "results": results}, indent=1))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
