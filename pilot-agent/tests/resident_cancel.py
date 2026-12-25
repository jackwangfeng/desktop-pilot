"""Run with python3 -B tests/resident_cancel.py /path/to/pilot-resident (POSIX).

The resident is real. Two loopback mock model servers and a fake pilot-cli
provide independent application logs. No desktop access or model keys.
"""
import json
import os
from pathlib import Path
import queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from adaptive_faults import ALL, CITY, DONE, TASK, TEAM, APPLY, Model, events, group_alive, wait_until
from resident_faults import GOOD, Learn, REVIEW, learn_request

BINARY = Path(sys.argv[1]).resolve() if __name__ == "__main__" else None
PREPARE = dict(op="prepare", window=42)
LEARN = learn_request(Learn())
AUTO = dict(LEARN, op="auto", request_id="business-123")
LATENCIES = []


def cancel(task_id):
    return dict(op="cancel", task_id=task_id)


class ResidentCancel(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.log = self.root / "cli.jsonl"
        self.mode = self.root / "mode"
        self.mode.write_text("{}")
        app = self.root / "pilot-cli"
        app.write_text(f"""#!/usr/bin/env python3
import sys, os, json
from pathlib import Path
sys.path.insert(0, {str(Path(__file__).resolve().parent)!r})
from fake_pilot_cli import Fake
Fake(sys.argv[1:], dict(os.environ, **json.loads(Path('mode').read_text()))).serve()
""")
        app.chmod(0o700)
        self.fast, self.slow = self.server(), self.server()
        self.bin = shutil.copy(BINARY, self.root / "pilot-resident")
        env = {k: v for k, v in os.environ.items() if not k.startswith("FAKE_PILOT_")}
        env.update(FAKE_PILOT_LOG=str(self.log), PYTHONDONTWRITEBYTECODE="1")
        self.child = subprocess.Popen(
            [self.bin, str(self.fast.server_port), "fast", "--adaptive", "--write",
             "--skills", "skills", "--review", str(self.slow.server_port), "slow"],
            start_new_session=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, cwd=self.root, env=env)
        self.addCleanup(self.close)
        self.lines = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()

    def server(self):
        model = Model([])
        threading.Thread(target=model.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(model.server_close)
        self.addCleanup(model.shutdown)
        self.addCleanup(model.stop.set)
        return model

    def close(self):
        self.child.stdin.close()
        try:
            self.assertEqual(self.child.wait(timeout=2), 0)
            self.assertTrue(wait_until(lambda: not group_alive(self.child.pid), 1))
        finally:
            if group_alive(self.child.pid):
                os.killpg(self.child.pid, signal.SIGKILL)
                self.child.wait()
            self.child.stdout.close()

    def read(self):
        for line in self.child.stdout:
            self.lines.put(json.loads(line))

    def send(self, *messages):
        self.child.stdin.write("".join(json.dumps(item) + "\n" for item in messages))
        self.child.stdin.flush()

    def get(self, **expected):
        reply = self.lines.get(timeout=3)
        for key, value in expected.items():
            self.assertEqual(reply.get(key), value, reply)
        return reply

    def applied(self):
        return [r["name"] for r in events(self.log) if r["event"] == "applied"]

    def prepare(self):
        self.send(PREPARE)
        self.get(ready=True)

    def wait_for_cli(self, scenario, at):
        self.mode.write_text(json.dumps(dict(FAKE_PILOT_SCENARIO=scenario, FAKE_PILOT_AT=at)))

    def interrupt(self, task_id, error="cancelled"):
        start = time.monotonic()
        self.send(cancel(task_id))
        report = self.get(ok=False, error=error, task_id=task_id)
        self.get(op="cancel", task_id=task_id, accepted=True)
        elapsed = (time.monotonic() - start) * 1000
        LATENCIES.append(elapsed)
        self.assertLess(elapsed, 500)
        self.assertNotIn("skill", report)
        return report

    def test_model_wait_cancel_next_task_and_late_cancel(self):
        self.fast.replies.extend([[3, *ALL], ALL])
        self.prepare()
        self.send(dict(LEARN, task_id=1))
        self.assertTrue(wait_until(lambda: self.fast.bodies, 2))
        self.interrupt(1)
        self.assertFalse(self.applied())
        self.send(LEARN)
        self.get(error="not_prepared")
        self.prepare()
        self.send(dict(LEARN, task_id=2), cancel(1))
        self.get(task_id=2, ok=True)
        self.get(task_id=1, accepted=False)
        self.send(dict(LEARN, task_id=1))
        self.get(error="stale_task_id")
        self.assertEqual(self.applied(), DONE)

    def test_queued_and_repeated_cancel(self):
        self.fast.replies.extend([[3, *ALL], ALL])
        self.send(dict(AUTO, task_id=3))
        self.assertTrue(wait_until(lambda: self.fast.bodies, 2))
        self.send(dict(AUTO, task_id=4), cancel(4), cancel(4), cancel(3))
        self.get(task_id=3, error="cancelled")
        self.get(task_id=4, error="cancelled")
        self.get(task_id=4, accepted=True)
        self.get(task_id=4, accepted=False)
        self.get(task_id=3, accepted=True)
        self.assertFalse(self.applied())
        self.assertEqual(len(self.fast.bodies), 1)
        self.send(dict(AUTO, task_id=5))
        self.get(ok=True)
        self.assertEqual(self.applied(), DONE)

    def test_hung_prepare(self):
        self.wait_for_cli("hang_observe", 1)
        self.send(dict(PREPARE, task_id=1))
        self.assertTrue(wait_until(lambda: any(r["event"] == "trigger" for r in events(self.log)), 2))
        self.interrupt(1)
        self.send(LEARN)
        self.get(error="not_prepared")
        self.mode.write_text("{}")
        self.prepare()

    def test_cancel_during_button_dispatch_never_resubmits(self):
        self.fast.replies.extend([ALL, ALL])
        self.wait_for_cli("hang_dispatch", 3)
        self.send(dict(AUTO, task_id=1))
        self.assertTrue(wait_until(lambda: self.applied() == DONE, 2))
        self.assertTrue(self.interrupt(1, error="outcome_unknown")["write_started"])
        self.mode.write_text("{}")
        self.send(dict(AUTO, task_id=2))
        self.get(error="duplicate_request")
        self.assertEqual(self.applied(), DONE)
        self.send(dict(AUTO, task_id=3, request_id="business-124"))
        self.get(ok=True)
        self.assertEqual(self.applied(), DONE * 2)

    def test_cancel_replay(self):
        self.fast.replies.append(ALL)
        self.prepare()
        self.send(LEARN)
        skill = self.get(ok=True)["skill"]
        self.wait_for_cli("hang_dispatch", 1)
        self.prepare()
        self.send(dict(op="replay", task_id=1, skill=skill, task=TASK, window=42, values=GOOD))
        self.assertTrue(wait_until(lambda: len(self.applied()) == 4, 2))
        self.interrupt(1, error="outcome_unknown")
        self.assertEqual(self.applied(), DONE + ["City"])
        self.assertEqual(len(self.fast.bodies), 1)

    def test_review_cancel_and_reuse(self):
        self.fast.replies.extend([[REVIEW], [REVIEW], [TEAM, APPLY]])
        self.slow.replies.extend([[3, CITY], [CITY]])
        self.prepare()
        self.send(dict(LEARN, task_id=8))
        self.assertTrue(wait_until(lambda: self.slow.bodies, 2))
        self.interrupt(8)
        self.assertFalse(self.applied())
        self.send(dict(AUTO, task_id=9))
        self.get(ok=True, fast_requests=2, reviews=1)
        self.assertEqual(self.applied(), DONE)
        self.assertEqual([b["model"] for b in self.fast.bodies], ["fast"] * 3)
        self.assertEqual([b["model"] for b in self.slow.bodies], ["slow"] * 2)

    def test_id_validation_and_wrong_id(self):
        for value in (0, -1, 2**53, "1", None, True):
            self.send(dict(PREPARE, task_id=value), cancel(value))
            self.get(error="bad_request")
            self.get(error="bad_request")
        self.fast.replies.append([0.2, *ALL])
        self.send(dict(AUTO, task_id=12))
        self.assertTrue(wait_until(lambda: self.fast.bodies, 2))
        self.send(cancel(13))
        self.get(ok=True)
        self.get(task_id=13, accepted=False)
        self.assertEqual(self.applied(), DONE)

    def test_invalid_review_flags(self):
        for flags in (["--review", "123", "slow"], ["--adaptive", "--review", "0", "slow"],
                      ["--adaptive", "--review", "1", " "]):
            p = subprocess.run([self.bin, "123", "fast", *flags], input=b"", capture_output=True, timeout=2)
            self.assertNotEqual(p.returncode, 0)


if __name__ == "__main__":
    result = unittest.main(argv=sys.argv[:1], exit=False).result
    print(json.dumps({"cancel_ms": LATENCIES}))
    sys.exit(not result.wasSuccessful())
