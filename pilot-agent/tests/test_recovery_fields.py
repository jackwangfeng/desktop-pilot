"""Self-test: a correct Python agent passes, and each planted bug is caught."""
import json
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import recovery_fields

AGENT = r'''
import fcntl, hashlib, http.client, json, subprocess, sys
from pathlib import Path
a = sys.argv[1:]
opt = lambda name, n=1: a[a.index(name) + n]
task, values = (json.loads(Path(p).read_text()) for p in (a[0], "values.json"))
port = json.loads(Path(a[1]).read_text())["port"]
flag = "--recover-fields" in a
root = Path("skills"); root.mkdir(exist_ok=True)
skill, notes = root / "skill.json", root / ".requests"; notes.mkdir(exist_ok=True)
note = notes / hashlib.sha256(opt("--request-id").encode()).hexdigest()
class Fail(Exception): pass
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
find = lambda seen, s: next(c["id"] for c in seen["controls"] if c["name"] == s["name"] and s["op"] in c["actions"])
def plan():
    c = http.client.HTTPConnection("127.0.0.1", port)
    c.request("POST", "/v1/chat/completions", "{}")
    return [json.loads(l) for l in "".join(json.loads(l[6:])["choices"][0]["delta"].get("content", "")
            for l in c.getresponse() if l.startswith(b"data: {")).splitlines()]
def run():
    old = note.read_bytes() if note.exists() else None
    if old is not None and not flag and BUG != "ignores_flag": raise Fail("duplicate_request")
    replay = skill.exists()
    if old is not None and not replay and BUG != "relearns": raise Fail("recovery_requires_skill")
    seen = see()
    if any(c["name"] == "Completed" for c in seen["controls"]) and BUG != "resends_button": raise Fail("already_satisfied")
    steps = json.loads(skill.read_text()) if replay else plan()
    for s in steps:
        if "value" in s: s["value"] = values[s["name"]]
    w = seen["window"]
    bound = [w["xid"], w["title"]]
    if BUG != "ignores_pid": bound.append(w["pid"])
    if BUG != "ignores_started": bound.append(w["process_started"])
    if BUG == "binds_rect": bound.append(w["rect"])
    if BUG != "ignores_params": bound += [task, values]
    head = b"DP1-" + hashlib.sha256(json.dumps(bound).encode()).hexdigest().encode() + b":"
    if not flag and BUG != "ignores_flag": head = b""
    log = open(note, "ab")
    if BUG != "no_lock":
        try: fcntl.flock(log, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError: raise Fail("duplicate_request")
        old = note.read_bytes() if old is not None else None
    def put(data): log.write(data); log.flush()
    first = 0
    if old is None: put(head)
    else:
        if BUG == "accepts_empty" and not old: old = head
        if BUG == "accepts_any_header" and old[:4] == b"DP1-": old = head + old[69:]
        done = old[len(head):]
        if not old.startswith(head) or not head: raise Fail("duplicate_request")
        if BUG == "refuses_header_only" and not done: raise Fail("duplicate_request")
        first = len(done)
        if done.strip(b"F"):
            if BUG == "claims_ok": return
            if BUG != "resends_button": raise Fail("duplicate_request")
            first = len(steps) - 1
        back = {"checks_nothing": [], "checks_last": steps[:first][-1:], "checks_first": steps[:1]}.get(BUG, steps[:first])
        for n, s in enumerate(back):
            if s["op"] == "set_text":
                if n and BUG != "reuses_frame": seen = see()
                try: ask(op="verify_text", frame=seen["frame"], id=find(seen, s), value=s["value"])
                except Fail:
                    if BUG != "refills_on_mismatch": raise
                    first = steps.index(s); break
        if BUG == "refills": first -= 1
    for s in steps[first:]:
        seen, mark = see(), b"F" if s["op"] == "set_text" else b"B"
        if BUG != "notes_after" and head: put(mark)
        try: ask(op=s["op"], id=find(seen, s), frame=seen["frame"], **({"value": s["value"]} if "value" in s else {}))
        except Fail as e:
            if BUG == "takes_back_takeover" and str(e) == "user_takeover": log.truncate(note.stat().st_size - 1)
            raise
        if BUG == "notes_after" and head: put(mark)
    see()
    if head: put(b"C")
    skill.write_text(json.dumps(steps))
r = {"ok": True, "error": None, "skill_saved": True}
try: run()
except Fail as e: r = {"ok": False, "error": str(e)}
except StopIteration: r = {"ok": False, "error": "missing_control"}
cli.kill(); cli.wait()
print(json.dumps(r)); sys.exit(not r["ok"])
'''
# Each bug with one case that must catch it.
BUGS = {
    "refills": "field1_dropped", "refills_on_mismatch": "value_edited", "checks_nothing": "field1_not_applied",
    "checks_last": "earlier_value_edited", "checks_first": "field2_not_applied", "reuses_frame": "field2_dropped",
    "ignores_pid": "other_pid", "ignores_started": "other_start_time", "binds_rect": "window_moved",
    "ignores_params": "other_unwritten_value", "ignores_flag": "flag_missing_on_restart",
    "accepts_empty": "journal_empty", "accepts_any_header": "journal_header_wrong",
    "refuses_header_only": "journal_header_only", "takes_back_takeover": "takeover_refused_field1",
    "relearns": "interrupted_learning", "resends_button": "takeover_refused_button",
    "claims_ok": "button_not_applied", "notes_after": "field2_dropped", "no_lock": "parallel_recovery",
}


class RecoveryFields(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def agent(self, bug=None):
        path = self.tmp / f"agent-{bug}"
        path.write_text(f"#!{sys.executable} -IS\nBUG = {bug!r}\n{AGENT}")
        path.chmod(0o700)
        return path

    def test_correct_agent_passes(self):
        p = subprocess.run([sys.executable, "-B", recovery_fields.__file__, self.agent()],
                           capture_output=True, text=True, timeout=100)
        report = json.loads(p.stdout)
        bad = [r for r in report["results"] if not r["ok"]]
        self.assertEqual((p.returncode, bad), (0, []), p.stderr)
        self.assertEqual(report["runs"], len(recovery_fields.NAMES))

    def test_each_planted_bug_is_caught(self):
        def check(item):
            return item, recovery_fields.run_all(self.agent(item[0]), [item[1]], jobs=1)
        with ThreadPoolExecutor(4) as pool:
            for (bug, case), report in pool.map(check, BUGS.items()):
                with self.subTest(bug):
                    self.assertEqual(report["failed"], [case], bug)
                    print(f"{bug}: {report['results'][0]['problems'][0]}", file=sys.stderr)


if __name__ == "__main__":
    unittest.main()
