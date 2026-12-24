"""Self-test: a correct fake passes, and each planted bug is caught."""
import json
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import memory_facts

FAKE = r'''
import fcntl, json, re, sys, time, unicodedata, pathlib
root = pathlib.Path(sys.argv[2])
if BUG == "shared_dir": root = pathlib.Path.home()
q = json.loads(sys.stdin.buffer.read()); op = q["op"]
lock = open(root / "lock", "a")
if BUG != "no_lock": fcntl.flock(lock, fcntl.LOCK_EX)
f = root / "db.json"
db = json.loads(f.read_text()) if f.exists() else {"n": 0, "rows": []}
rows = db["rows"]
if BUG == "no_lock": time.sleep(.05)
def out(**r):
    f.write_text(json.dumps(db)); print(json.dumps(r)); sys.exit()
def add(key, text):
    db["n"] += 1; rows.append({"id": str(db["n"]), "key": key, "text": text}); return str(db["n"])
control = lambda s: any(unicodedata.category(c) == "Cc" for c in s)
if op == "set":
    k = q["key"]
    if (not k and BUG != "empty_key") or (control(k) and BUG != "control_key"): out(ok=False, error="bad_key")
    old = [r for r in rows if r["key"] == k]
    if old and BUG == "same_id": old[0]["text"] = q["text"]; out(ok=True, id=old[0]["id"])
    if BUG not in ("keeps_old", "revives_old"): rows[:] = [r for r in rows if r["key"] != k]
    if BUG == "revives_old":
        for r in old: r["hidden"] = True
    if BUG == "evicts" and len(rows) >= 50: rows.pop(0)
    out(ok=True, id=add(k, q["text"]))
if op == "remember": out(ok=True, id=add(None, q["text"]))
if op == "get":
    hit = [r for r in rows if r["key"] == q["key"] or BUG == "fuzzy_key" and r["key"] and q["key"] in r["key"]]
    if hit: out(ok=True, found=True, text=hit[-1]["text"])
    out(ok=True, found=False, **({"text": "maybe Oslo"} if BUG == "guesses" else {}))
if op == "forget":
    if BUG != "forget_noop":
        gone = [r["key"] for r in rows if r["id"] == q["id"]]
        rows[:] = [r for r in rows if r["id"] != q["id"]]
        for r in rows:
            if r["key"] in gone: r.pop("hidden", None)
    out(ok=True)
if op == "clear":
    if q.get("confirm") is not True and BUG != "clear_unconfirmed": out(ok=False, error="confirm")
    rows.clear(); out(ok=True)
if op == "search":
    s = q["query"]; limit = q.get("limit", 100)
    if BUG != "no_cap": limit = min(limit, 100)
    text = lambda r: r["text"][:40] if BUG == "title_only" else r["text"]
    match = (lambda t: re.search(s, t)) if BUG == "regex" else (lambda t: s in t)
    if BUG == "ascii_only" and not s.isascii(): out(ok=True, entries=[])
    title = lambda t: t[:40] if BUG == "raw_title" else "".join(" " if control(c) else c for c in t[:40])
    out(ok=True, entries=[{"id": r["id"], "title": title(r["text"])} for r in rows
                          if match(text(r)) and not r.get("hidden")][:limit])
'''
BUGS = {
    "same_id": "correction", "keeps_old": "correction", "revives_old": "forget",
    "forget_noop": "forget", "fuzzy_key": "unknown", "guesses": "unknown", "empty_key": "bad_keys",
    "control_key": "bad_keys", "clear_unconfirmed": "clear", "shared_dir": "isolation",
    "regex": "literal_search", "title_only": "literal_search", "ascii_only": "literal_search",
    "raw_title": "note", "no_lock": "parallel_writes", "evicts": "after_gap_100", "no_cap": "after_gap_100",
}


def fake(folder, bug=None):
    path = Path(folder) / f"fake-{bug}"
    path.write_text(f"#!{sys.executable} -IS\nBUG = {bug!r}\n{FAKE}")
    path.chmod(0o700)
    return str(path)


class MemoryFacts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = tmp.name

    def test_correct_program_passes_through_the_command_line(self):
        p = subprocess.run([sys.executable, "-B", memory_facts.__file__, fake(self.tmp)],
                           capture_output=True, text=True, timeout=60)
        report = json.loads(p.stdout)
        self.assertEqual((p.returncode, report["failed"]), (0, []), p.stdout + p.stderr)
        self.assertEqual(len(report["results"]), 13)

    def test_each_planted_bug_is_caught(self):
        def check(item):
            bug, case = item
            return bug, memory_facts.run_all(fake(self.tmp, bug), only=case, jobs=1)
        with ThreadPoolExecutor(4) as pool:
            for bug, report in pool.map(check, BUGS.items()):
                with self.subTest(bug):
                    self.assertEqual(report["failed"], [BUGS[bug]])
                    print(f"{bug}: {report['results'][0]['problem']}", file=sys.stderr)

    def test_broken_output_and_bad_usage(self):
        path = Path(self.tmp) / "broken"
        path.write_text("#!/bin/sh\ncat >/dev/null\necho '{\"ok\":true}{}'\n")
        path.chmod(0o700)
        report = memory_facts.run_all(str(path), gaps=(10,))
        self.assertEqual(len(report["failed"]), 12)
        for args in (["/nonexistent"], [str(path), "--only", "nope"], [str(path), "--gaps", "x"]):
            p = subprocess.run([sys.executable, "-B", memory_facts.__file__, *args], capture_output=True, timeout=20)
            self.assertEqual(p.returncode, 2)


if __name__ == "__main__":
    unittest.main()
