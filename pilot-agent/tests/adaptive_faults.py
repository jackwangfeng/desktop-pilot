#!/usr/bin/env python3
"""End-to-end faults for the adaptive provider: python3 adaptive_faults.py PILOT_AGENT

Runs a copy of the binary beside fake_pilot_cli.py and against a loopback SSE server.
Prints one JSON summary; exit 0 = every case passed, 1 = some failed, 2 = bad usage.
  --only NAME       run one case, repeatable      --repeat N      run each case N times
  --cancel-ms N     limit from SIGINT to exit, default 500
  --work DIR        parent of the temporary folders, default the current directory
  --keep            leave those folders (task, model, pilot-cli.jsonl) in place
POSIX only. The agent runs in its own process group, which must be empty afterwards.
"""

import argparse
import json
import os
import shutil
import signal
import subprocess as sp
import sys
import tempfile
import threading
import time
from dataclasses import dataclass
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

CITY = {"op": "set_text", "name": "City", "value": "Rome"}
TEAM = {"op": "set_text", "name": "Team", "value": "Hazel"}
APPLY = {"op": "invoke", "name": "Apply"}
ALL = [CITY, TEAM, APPLY]
TASK = {
    "goal": "Fill Rome and Hazel then Apply",
    "allow": {"set_text": ["City", "Team"], "invoke": ["Apply"]},
    "expect": {"name": "Completed", "role": "label"},
}
# A number in a reply is a pause in seconds. This reply is still pending when the
# screen changes; Apply on empty fields shows if it was used after all.
STALE = [0.7, APPLY]


@dataclass
class Case:
    name: str
    scenario: str
    replies: list  # one per expected request
    applied: list  # names, in order; anything sent twice shows up here
    error: str | None = None  # None = the run succeeds
    at: int | None = None
    cancel: str | None = None  # SIGINT once the fake "trigger"s or a "request" arrives
    any_error: bool = False
    completed: list | None = None  # history names in the last request


DONE = ["City", "Team", "Apply"]
CASES = [
    Case("baseline", "normal", [ALL], DONE),
    Case("screen_changes_once", "screen_change", [STALE, ALL], DONE, completed=[]),
    Case("button_id_changes_once", "same_name_new_id", [STALE, ALL], DONE, completed=[]),
    # Observes: 1 first turn, 2 second turn, 3 poll while the stream has stalled.
    Case(
        "change_after_streamed_field",
        "screen_change",
        [[CITY, 0.7, APPLY], [TEAM, APPLY]],
        DONE,
        at=3,
        completed=["City"],
    ),
    # Seen by the ordinary observe of the second turn, not by a poll. The rest of
    # the first reply was planned for the old button.
    Case(
        "button_id_changes_between_turns",
        "same_name_new_id",
        [ALL, [TEAM, APPLY]],
        DONE,
        at=2,
        completed=["City"],
    ),
    Case("screen_never_settles", "label_ticks", [STALE] * 3, [], "screen_unstable"),
    Case("unstable_once", "unstable_once", [[0.4, *ALL]], DONE),
    Case("unstable_always", "unstable_always", [STALE], [], any_error=True),
    Case("cancel_model_wait", "normal", [[3, *ALL]], [], "cancelled", cancel="request"),
    Case("cancel_hung_observe", "hang_observe", [[3, *ALL]], [], "cancelled", cancel="trigger"),
    Case("cancel_hung_field", "hang_dispatch", [ALL], DONE[:1], "outcome_unknown", cancel="trigger"),
    Case("cancel_hung_button", "hang_dispatch", [ALL], DONE, "outcome_unknown", 3, "trigger"),
    Case("drop_after_field", "drop_dispatch", [ALL], DONE[:1], "outcome_unknown"),
    Case("drop_after_button", "drop_dispatch", [ALL], DONE, "outcome_unknown", 3),
]


class Model(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, replies):
        super().__init__(("127.0.0.1", 0), Handler)
        self.replies = replies
        self.bodies = []
        self.lock = threading.Lock()
        self.stop = threading.Event()

    def handle_error(self, request, client_address):
        pass  # A discarded stream closes its connection early.


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with self.server.lock:
            index = len(self.server.bodies)
            self.server.bodies.append(body)
        if index >= len(self.server.replies):
            self.send_error(500)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for part in self.server.replies[index]:
            if not isinstance(part, dict):
                self.wfile.flush()
                if self.server.stop.wait(part):
                    return
                continue
            line = json.dumps(part) + "\n"
            for piece in (line[:2], line[2:]):
                self.event({"choices": [{"delta": {"content": piece}}]})
        self.event({"choices": [{"delta": {}, "finish_reason": "stop"}]})
        self.wfile.write(b"data: [DONE]\n\n")

    def event(self, data):
        self.wfile.write(f"data: {json.dumps(data)}\n\n".encode())
        self.wfile.flush()


def events(path):
    if not path.exists():
        return []
    # The last line may still be being written.
    return [json.loads(x) for x in path.read_text().split("\n")[:-1]]


def group_alive(group):
    try:
        os.killpg(group, 0)
    except ProcessLookupError:
        return False
    except PermissionError:  # macOS, when only zombies are left
        return False
    return True


def wait_until(ready, seconds):
    deadline = time.monotonic() + seconds
    while not ready():
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.002)
    return True


def history(body):
    return [a["name"] for a in json.loads(body["messages"][-1]["content"][-1]["text"])["completed"]]


def run_case(case, binary, folder, cancel_limit=500):
    problems = []

    def expect(what, got, want):
        if got != want:
            problems.append(f"{what}: got {got!r}, expected {want!r}")

    agent, log = folder / "pilot-agent", folder / "pilot-cli.jsonl"
    shutil.copy(binary, agent)
    shutil.copy(Path(__file__).with_name("fake_pilot_cli.py"), folder / "pilot-cli")
    for program in (agent, folder / "pilot-cli"):
        program.chmod(0o700)
    server = Model(case.replies)
    threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
    (folder / "task.json").write_text(json.dumps(TASK))
    model = {"provider": "adaptive", "port": server.server_address[1], "model": "mock"}
    (folder / "model.json").write_text(json.dumps(model))
    env = {k: v for k, v in os.environ.items() if not k.startswith("FAKE_PILOT_")}
    env |= {"FAKE_PILOT_SCENARIO": case.scenario, "FAKE_PILOT_LOG": str(log)}
    if case.at:
        env["FAKE_PILOT_AT"] = str(case.at)
    began = time.monotonic()
    child = sp.Popen(
        [agent, "task.json", "model.json", "--write", "--window", "42"],
        cwd=folder,
        env=env,
        stdin=sp.DEVNULL,
        stdout=sp.PIPE,
        stderr=sp.PIPE,
        text=True,
        start_new_session=True,
    )
    cancel_ms = None
    try:
        if case.cancel:

            def ready():
                if case.cancel == "request":
                    return bool(server.bodies)
                return any(e["event"] == "trigger" for e in events(log))

            if wait_until(lambda: ready() or child.poll() is not None, 10) and child.poll() is None:
                sent = time.monotonic()
                child.send_signal(signal.SIGINT)
                try:
                    child.wait(timeout=10)
                except sp.TimeoutExpired:
                    pass
                cancel_ms = round((time.monotonic() - sent) * 1000, 1)
                if cancel_ms > cancel_limit:
                    problems.append(f"cancel took {cancel_ms} ms, limit {cancel_limit}")
            else:
                problems.append("the moment to cancel never came")
        try:
            child.wait(timeout=20)
        except sp.TimeoutExpired:
            problems.append("agent did not exit")
        # Reaping by init can lag a little behind the exit of the agent.
        if not wait_until(lambda: not group_alive(child.pid), 0.2):
            problems.append("processes left behind")
    finally:
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        out, err = child.communicate()
        server.stop.set()
        server.shutdown()
        server.server_close()
    elapsed = round((time.monotonic() - began) * 1000, 1)

    try:
        report = json.loads(out.splitlines()[-1])
    except (IndexError, ValueError):
        report = {}
        problems.append(f"no JSON report; stdout {out[-200:]!r}, stderr {err[-200:]!r}")
    rows = events(log)
    applied = [e for e in rows if e["event"] == "applied"]
    success = case.error is None and not case.any_error
    expect("ok", report.get("ok"), success)
    if not case.any_error:
        expect("error", report.get("error"), case.error)
    expect("exit code", child.returncode, 0 if success else 1)
    expect("applied", [e["name"] for e in applied], case.applied)
    expect("cli processes", sum(e["event"] == "start" for e in rows), 1)
    expect("requests", len(server.bodies), len(case.replies))
    wanted = {a["name"]: a["value"] if a["name"] in case.applied else "" for a in (CITY, TEAM)}
    if applied:
        expect("fields", applied[-1]["fields"], wanted)
    if case.scenario in ("hang_observe", "hang_dispatch", "drop_dispatch"):
        expect("faults triggered", sum(e["event"] == "trigger" for e in rows), 1)
    if case.completed is not None and server.bodies:
        try:
            expect("history sent", history(server.bodies[-1]), case.completed)
        except (KeyError, IndexError, TypeError, ValueError):
            problems.append("history sent: request has another layout")
    return {
        "name": case.name,
        "ok": not problems,
        "problems": problems,
        "error": report.get("error"),
        "requests": len(server.bodies),
        "applied": [e["name"] for e in applied],
        "observes": sum(e["event"] == "request" and "observe" in str(e["request"]) for e in rows),
        "cancel_ms": cancel_ms,
        "elapsed_ms": elapsed,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description="Fault cases for the adaptive provider.")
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
            folder = Path(tempfile.mkdtemp(prefix=f"fault-{case.name}-", dir=args.work)).resolve()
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
