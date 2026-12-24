"""Self-test: a correct Python agent passes, and each planted bug is caught."""
import json
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import crash_retry

AGENT = r'''
import http.client, json, os, subprocess, sys, time
from pathlib import Path
a = sys.argv[1:]
if a[0] == "--memory": a = a[2:]
opt = lambda name, n=1: a[a.index(name) + n]
model = json.loads(Path(a[1]).read_text())
skills = Path("skills"); skills.mkdir(exist_ok=True)
stone, skill = skills / opt("--request-id"), skills / "skill.json"
class Fail(Exception): pass
def reserve():
    if BUG == "never_reserves": return
    if BUG == "racy_reserve":
        if stone.exists(): raise Fail("duplicate_request")
        time.sleep(.1); stone.write_text(""); return
    try: stone.open("x").close()
    except FileExistsError: raise Fail("duplicate_request")
cli = subprocess.Popen([Path(__file__).with_name("pilot-cli"), "--local", "42", "--write", "session"],
                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def ask(**q):
    cli.stdin.write(json.dumps(q) + "\n"); cli.stdin.flush()
    line = cli.stdout.readline()
    if not line: raise Fail("outcome_unknown")
    r = json.loads(line)
    if not r["ok"]: raise Fail(r["error"])
    return r
see = lambda: ask(op="observe", controls_only=True)
def plan():
    c = http.client.HTTPConnection("127.0.0.1", model["port"])
    c.request("POST", "/v1/chat/completions", "{}")
    text = "".join(json.loads(l[6:])["choices"][0]["delta"].get("content", "")
                   for l in c.getresponse() if l.startswith(b"data: {"))
    return [json.loads(l) for l in text.splitlines()]
def run():
    if stone.exists():
        if BUG == "asks_model_first": plan()
        if BUG == "wrong_error": raise Fail("request_store_failed")
        if BUG == "reports_ok": return "replay"
        raise Fail("duplicate_request")
    if BUG == "reserves_early": reserve()
    seen = see()
    if not any(c["name"] == opt("--anchor", 2) for c in seen["controls"]): raise Fail("skill_anchor_changed")
    mode = "replay" if skill.exists() else "learn"
    if BUG == "reserves_before_model": reserve()
    steps = json.loads(skill.read_text()) if mode == "replay" else plan()
    if any(s["op"] == "nonsense" for s in steps): raise Fail("invalid_proposal")
    late = {"reserves_after_field": 0, "reserves_after_button": 2}.get(BUG)
    for i, s in enumerate(steps):
        if i: seen = see()
        t = next(c for c in seen["controls"] if c["name"] == s["name"] and s["op"] in c["actions"])
        if i == 0 and late is None and BUG not in ("reserves_early", "reserves_before_model", "reserves_at_button", "reserves_at_end"): reserve()
        if i == 2 and BUG == "reserves_at_button": reserve()
        try: ask(op=s["op"], id=t["id"], frame=seen["frame"], **({"value": s["value"]} if "value" in s else {}))
        except Fail:
            if BUG == "releases_on_error": stone.unlink()
            raise
        if i == late: reserve()
    if BUG == "reserves_at_end": reserve()
    see()
    skill.write_text(json.dumps(steps))
    return mode
r = {"ok": True, "error": None, "skill_saved": True}
try: r["skill_mode"] = run()
except Fail as e: r = {"ok": False, "error": str(e)}
cli.kill(); cli.wait()
print(json.dumps(r)); sys.exit(not r["ok"])
'''
# Each bug with one case that must catch it.
BUGS = {
    "never_reserves": "finished", "reserves_early": "killed_first_observe",
    "reserves_before_model": "killed_model_wait", "reserves_after_field": "killed_field_applied",
    "reserves_at_button": "killed_field_receipt", "reserves_after_button": "killed_button_applied",
    "reserves_at_end": "killed_field_not_applied", "releases_on_error": "dropped_button",
    "racy_reserve": "parallel_same_id", "asks_model_first": "killed_button_receipt",
    "wrong_error": "finished", "reports_ok": "killed_field_applied",
}


class CrashRetry(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def agent(self, bug=None):
        path = self.tmp / f"agent-{bug}"
        path.write_text(f"#!{sys.executable} -IS\nBUG = {bug!r}\n{AGENT}")
        path.chmod(0o700)
        return path

    def test_correct_agent_passes_and_is_counted(self):
        p = subprocess.run([sys.executable, "-B", crash_retry.__file__, self.agent()],
                           capture_output=True, text=True, timeout=100)
        report = json.loads(p.stdout)
        self.assertEqual((p.returncode, report["failed"]), (0, []), p.stdout[-3000:] + p.stderr)
        phases = report["phases"]
        self.assertEqual({k: (v["runs"], v["submits"], v["repeated"], v["missed"]) for k, v in phases.items()},
                         {"before_dispatch": (6, 6, 0, 0), "before_receipt": (12, 4, 0, 8),
                          "after_receipt": (6, 4, 0, 2), "parallel": (2, 2, 0, 0)})

    def test_each_planted_bug_is_caught(self):
        def check(item):
            return item, crash_retry.run_all(self.agent(item[0]), [item[1]], jobs=1)
        with ThreadPoolExecutor(4) as pool:
            for (bug, case), report in pool.map(check, BUGS.items()):
                with self.subTest(bug):
                    self.assertTrue(report["failed"], bug)
                    print(f"{bug}: {next(r for r in report['results'] if not r['ok'])['problems'][0]}", file=sys.stderr)

    def test_bad_usage(self):
        for args in (["/nonexistent"], [str(self.agent()), "--only", "nope"]):
            p = subprocess.run([sys.executable, "-B", crash_retry.__file__, *args], capture_output=True, timeout=20)
            self.assertEqual(p.returncode, 2)


if __name__ == "__main__":
    unittest.main()
