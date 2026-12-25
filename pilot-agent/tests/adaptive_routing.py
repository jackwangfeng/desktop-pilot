"""python3 -B pilot-agent/tests/adaptive_routing.py target/debug/pilot-agent (POSIX)."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest

from adaptive_faults import ALL, APPLY, CITY, TASK, TEAM, Model, events, history

REVIEW = {"op": "review"}
LISTEN = {"op": "listen"}


class Routes(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.agent = shutil.copy(AGENT, self.root / "pilot-agent")
        cli = self.root / "pilot-cli"
        shutil.copy(Path(__file__).with_name("fake_pilot_cli.py"), cli)
        cli.chmod(0o700)
        self.fast, self.review = Model([]), Model([])
        for server in (self.fast, self.review):
            threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)

    def execute(self, expected, *, error=None, catalog=False, reviews=1):
        config = dict(provider="adaptive", model="small", port=self.fast.server_port,
                      review=dict(model="large", port=self.review.server_port))
        (self.root / "task").write_text(json.dumps(TASK))
        (self.root / "model").write_text(json.dumps(config))
        args = [self.agent, "task", "model"]
        if catalog:
            (self.root / "values").write_text(json.dumps({"City": "Rome", "Team": "Hazel"}))
            args.extend(["--skills", "cache", "values", "--anchor", "label", "Workspace"])
        args.extend(["--write", "--window", "42"])
        env = {k: v for k, v in os.environ.items() if not k.startswith("FAKE_PILOT_")}
        result = subprocess.run(args, cwd=self.root, env=env, capture_output=True,
                                stdin=subprocess.DEVNULL, text=True, timeout=8)
        report = json.loads(result.stdout)
        self.assertEqual(report["ok"], error is None, report)
        self.assertEqual(report.get("error"), error, report)
        stats = report if catalog else report["adaptive"]
        self.assertEqual(stats["fast_requests"], len(self.fast.replies))
        self.assertEqual(stats["reviews"], reviews)
        self.assertEqual(stats["requests"], reviews + len(self.fast.replies))
        self.assertEqual(len(self.fast.bodies), len(self.fast.replies))
        self.assertEqual(len(self.review.bodies), reviews)
        for server, name in [(self.fast, "small"), (self.review, "large")]:
            for body in server.bodies:
                self.assertEqual(body["model"], name)
                self.assertEqual(body["chat_template_kwargs"]["enable_thinking"], name == "large")
        writes = [e["name"] for e in events(self.root / "pilot-cli.jsonl") if e["event"] == "applied"]
        self.assertEqual(writes, expected)

    def test_simple_form_stays_fast(self):
        self.fast.replies = [ALL]
        self.execute(["City", "Team", "Apply"], reviews=0)

    def test_review_then_return_to_fast(self):
        self.fast.replies = [[CITY, REVIEW], [APPLY]]
        self.review.replies = [[TEAM]]
        self.execute(["City", "Team", "Apply"], catalog=True)
        self.assertEqual(history(self.review.bodies[0]), ["City"])
        self.assertEqual(history(self.fast.bodies[1]), ["City", "Team"])

    def test_duplicate_discards_stale_stream(self):
        self.fast.replies = [[CITY, CITY, APPLY], [APPLY]]
        self.review.replies = [[TEAM]]
        self.execute(["City", "Team", "Apply"])
        self.assertEqual(history(self.review.bodies[0]), ["City"])

    def test_cycle_routes_once(self):
        self.fast.replies = [[LISTEN], [LISTEN], [TEAM, APPLY]]
        self.review.replies = [[CITY]]
        self.execute(["City", "Team", "Apply"])

    def test_review_outage_after_write_does_not_retry(self):
        self.fast.replies = [[CITY, REVIEW]]
        # The model fixture returns HTTP 500 without a scripted reply.
        self.execute(["City"], error="incomplete_response")

    def test_review_cannot_repeat_a_write(self):
        self.fast.replies = [[CITY, REVIEW]]
        self.review.replies = [[CITY]]
        self.execute(["City"], error="invalid_review")


if __name__ == "__main__":
    AGENT = Path(sys.argv.pop(1)).resolve()
    unittest.main()
