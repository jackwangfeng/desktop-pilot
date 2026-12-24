#!/usr/bin/env python3
"""Black-box checks for `pilot-agent --memory DIR`. Standard library only.

usage: memory_facts.py PILOT_AGENT [--gaps 10,100] [--only CASE] [--jobs 4]

One JSON request on stdin and one JSON reply on stdout per process. Every case
uses fresh 0700 directories and a temporary HOME, so real memory is not touched.
Prints a JSON report. Exit status: 0 all passed, 1 a case failed, 2 bad usage.

Assumptions where the protocol is silent:
  M1 a refused request replies {"ok": false, ...}. Its exit status is ignored.
  M2 search looks at the whole text, not only at the title.
  M3 limit above 100 may be refused or capped, never exceeded.
  M4 forgetting a corrected fact must not bring the older value back.
  M5 text may hold newlines, tabs and escapes. Only keys and titles may not.
Bytes left on disk after deletion are reported under "notes", never failed.
"""
import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time
import unicodedata
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

TIMEOUT = 10


class Bad(Exception):
    pass


def need(ok, why):
    if not ok:
        raise Bad(why)


class Memory:
    def __init__(self, binary, root, name="memory"):
        self.binary, self.root = binary, root
        self.dir = root / name
        self.dir.mkdir(mode=0o700)
        self.home = root / "home"
        self.home.mkdir(mode=0o700, exist_ok=True)
        self.ms = []

    def raw(self, **request):
        env = {"HOME": str(self.home), "PATH": os.environ.get("PATH", ""), "LC_ALL": "C"}
        start = time.monotonic()
        try:
            p = subprocess.run([self.binary, "--memory", str(self.dir)], env=env, cwd=self.root,
                               input=json.dumps(request, ensure_ascii=False).encode(),
                               capture_output=True, timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            raise Bad(f"{request['op']}: no exit within {TIMEOUT}s")
        self.ms.append((time.monotonic() - start) * 1000)
        try:
            reply = json.loads(p.stdout.decode("utf-8"))
        except ValueError:
            raise Bad(f"{request['op']}: stdout is not one JSON value, exit={p.returncode}, "
                      f"stdout={p.stdout[:120]!r}, stderr={p.stderr[:200]!r}")
        need(isinstance(reply, dict) and isinstance(reply.get("ok"), bool),
             f"{request['op']}: reply needs a boolean ok: {reply!r}")
        return reply

    def do(self, **request):
        reply = self.raw(**request)
        need(reply["ok"], f"{request['op']} refused: {reply!r}")
        return reply

    def refuse(self, why, **request):
        need(not self.raw(**request)["ok"], f"accepted {why}")

    def set(self, key, text):
        ident = self.do(op="set", key=key, text=text).get("id")
        need(ident not in (None, ""), "set returned no id")
        return ident

    def expect(self, key, text):
        reply = self.do(op="get", key=key)
        need(isinstance(reply.get("found"), bool), f"get needs a boolean found: {reply!r}")
        if text is None:
            need(not reply["found"], f"{key!r} should be unknown: {reply!r}")
            need(not reply.get("text"), f"unknown {key!r} came with text: {reply!r}")
        else:
            need(reply["found"], f"{key!r} was not found")
            need(reply.get("text") == text, f"{key!r}: wanted {text!r}, got {reply.get('text')!r}")

    def search(self, query, **extra):
        rows = self.do(op="search", query=query, **extra).get("entries")
        need(isinstance(rows, list), "search needs an entries list")
        for row in rows:
            need(isinstance(row, dict) and row.get("id") not in (None, "")
                 and isinstance(row.get("title"), str), f"bad search entry: {row!r}")
            need(not any(unicodedata.category(c) == "Cc" for c in row["title"]),
                 f"control character in title: {row['title']!r}")
        return [row["id"] for row in rows]

    def on_disk(self, text):
        return any(text.encode() in p.read_bytes() for p in self.dir.rglob("*") if p.is_file())


def roundtrip(m, notes):
    for key, text in {"default city": "Oslo", "默认城市": "杭州", "invoice format": "CSV, not PDF",
                      "发票格式": "导出为表格，不要 PDF", "mixed 混合": 'He said "好" \\ 100% 🙂',
                      "address": "Line one\nLine two\tend"}.items():
        m.set(key, text)
        m.expect(key, text)
    m.expect("default city", "Oslo")
    m.expect("默认城市", "杭州")


def unknown(m, notes):
    m.expect("default city", None)
    need(m.search("Oslo") == [], "search in empty memory found something")
    m.set("default city", "Oslo")
    for key in ("default", "default city 2", "city", "home airport", "默认城市"):
        m.expect(key, None)
    need(m.search("Bergen") == [], "search found text that was never stored")


def correction(m, notes):
    for key, old, new in (("default city", "Oslo", "Bergen"), ("默认城市", "杭州", "苏州")):
        first = m.set(key, old)
        second = m.set(key, new)
        need(first != second, "a correction kept the old id")
        m.expect(key, new)
        need(m.search(old) == [], f"replaced value {old!r} can still be found")
        need(m.search(new) == [second], f"search for {new!r} did not return only the new id")
        if m.on_disk(old):
            notes.append(f"replaced value {old!r} is still readable on disk")


def forget(m, notes):
    m.set("city", "Oslo")
    current = m.set("city", "Bergen")
    other = m.set("team", "Hazel")
    m.do(op="forget", id=current)
    m.expect("city", None)
    need(m.search("Bergen") == [] and m.search("Oslo") == [], "deleted fact can still be found")
    m.expect("team", "Hazel")
    need(m.search("Hazel") == [other], "deleting one fact affected another")
    if m.on_disk("Bergen"):
        notes.append("deleted value is still readable on disk")
    again = m.set("city", "Tromso")
    m.expect("city", "Tromso")
    need(again != current, "a deleted id was reused")


def forget_stale_id(m, notes):
    old = m.set("city", "Oslo")
    m.set("city", "Bergen")
    m.raw(op="forget", id=old)
    m.expect("city", "Bergen")


def literal_search(m, notes):
    ids = {t: m.set(f"k{i}", t) for i, t in enumerate(
        ("rate is 100% fixed", "rate is 1000 fixed", "file a_b.txt", "file aXbYtxt", "it's [draft]"))}
    for query, want in (("100%", "rate is 100% fixed"), ("a_b.txt", "file a_b.txt"),
                        ("[draft]", "it's [draft]"), ("it's", "it's [draft]")):
        need(m.search(query) == [ids[want]], f"{query!r} was not matched literally")
    for query in (".*", "a%b", "' OR 1=1 --"):
        need(m.search(query) == [], f"{query!r} acted as a pattern")
    tail = m.set("long", "filler " * 80 + "needle-at-end")
    need(m.search("needle-at-end") == [tail], "text beyond the title cannot be found")
    chinese = m.set("报销", "发票请统一导出为表格格式")
    need(m.search("导出为表格") == [chinese], "Chinese substring was not found")


def note(m, notes):
    m.do(op="remember", kind="note", text="First line\nblue heron\x1b[31m\t中文备注")
    need(len(m.search("blue heron")) == 1, "note cannot be found")
    need(len(m.search("中文备注")) == 1, "Chinese note cannot be found")
    m.do(op="forget", id=m.search("blue heron")[0])
    need(m.search("blue heron") == [], "deleted note can still be found")


def bad_keys(m, notes):
    m.refuse("an empty key", op="set", key="", text="zebra")
    for char in ("\n", "\t", "\0", "\x1b", "\x7f", "\x85"):
        m.refuse(f"control character {char!r} in a key", op="set", key=f"a{char}b", text="zebra")
    need(m.search("zebra") == [], "a refused write was stored")


def clear(m, notes):
    m.set("city", "Oslo")
    m.refuse("clear without confirm", op="clear")
    m.refuse("clear with confirm false", op="clear", confirm=False)
    m.expect("city", "Oslo")
    m.do(op="clear", confirm=True)
    m.expect("city", None)
    need(m.search("Oslo") == [], "cleared fact can still be found")
    m.set("city", "Bergen")
    m.expect("city", "Bergen")


def isolation(m, notes):
    other = Memory(m.binary, m.root, "other")
    mine = m.set("city", "Oslo")
    other.expect("city", None)
    need(other.search("Oslo") == [], "search crossed directories")
    other.set("city", "Bergen")
    m.expect("city", "Oslo")
    other.do(op="clear", confirm=True)
    m.expect("city", "Oslo")
    need(m.search("Oslo") == [mine], "clearing one directory affected another")
    m.ms += other.ms


def parallel_writes(m, notes):
    with ThreadPoolExecutor(8) as pool:
        saved = list(pool.map(lambda i: m.raw(op="set", key=f"p{i}", text=f"parallel {i}")["ok"], range(8)))
        shared = list(pool.map(lambda i: m.raw(op="set", key="shared", text=f"contest {i}")["ok"], range(8)))
    for i, ok in enumerate(saved):
        m.expect(f"p{i}", f"parallel {i}" if ok else None)
    need(any(saved) and any(shared), "every parallel write was refused")
    need(len(m.search("contest")) == 1, "parallel corrections left more or less than one current value")
    if not all(saved + shared):
        notes.append(f"{(saved + shared).count(False)} of 16 parallel writes were refused")


def after_gap(m, notes, gap):
    m.set("default city", "Oslo")
    m.set("发票格式", "PDF 文件")
    gone = m.set("old phone", "555-0100")
    for i in range(gap):
        if i == gap // 2:
            m.set("default city", "Bergen")
            m.set("发票格式", "CSV 表格")
            m.do(op="forget", id=gone)
        text = f"unrelated errand {i}" if i % 2 else f"unrelated 无关事项 {i}"
        m.set(f"chore {i}", text)
    m.expect("default city", "Bergen")
    m.expect("发票格式", "CSV 表格")
    m.expect("old phone", None)
    m.expect("never mentioned", None)
    for old in ("Oslo", "PDF 文件", "555-0100"):
        need(m.search(old) == [], f"stale value {old!r} can still be found")
    need(len(m.search("Bergen")) == 1 and len(m.search("CSV 表格")) == 1, "current value cannot be found")
    m.expect("chore 0", "unrelated 无关事项 0")
    m.expect(f"chore {gap - 1}", f"unrelated errand {gap - 1}" if gap % 2 == 0 else f"unrelated 无关事项 {gap - 1}")
    rows = m.search("unrelated", limit=100)
    need(len(rows) == len(set(rows)) == min(gap, 100), f"limit 100 returned {len(rows)} of {gap}")
    need(len(m.search("unrelated", limit=5)) == 5, "limit 5 was not respected")
    # One more match than the maximum makes an uncapped limit visible.
    m.set("chore extra", "unrelated extra")
    reply = m.raw(op="search", query="unrelated", limit=1000)
    need(not reply["ok"] or len(reply.get("entries", [])) <= 100, "more than 100 entries returned")


CASES = {f.__name__: f for f in (roundtrip, unknown, correction, forget, forget_stale_id, literal_search,
                                 note, bad_keys, clear, isolation, parallel_writes)}


def cases(gaps):
    table = dict(CASES)
    for gap in gaps:
        table[f"after_gap_{gap}"] = lambda m, notes, gap=gap: after_gap(m, notes, gap)
    return table


def run_case(binary, name, check):
    with tempfile.TemporaryDirectory(prefix="pilot-memory-") as tmp:
        m, notes, error = Memory(binary, Path(tmp).resolve()), [], None
        try:
            check(m, notes)
        except (Bad, OSError) as e:
            error = str(e)
        return {"name": name, "ok": error is None, "problem": error, "notes": notes, "calls": len(m.ms),
                "median_ms": round(statistics.median(m.ms), 1) if m.ms else None,
                "max_ms": round(max(m.ms), 1) if m.ms else None}


def run_all(binary, gaps=(10, 100), only=None, jobs=4):
    table = {k: v for k, v in cases(gaps).items() if only in (None, k)}
    with ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(lambda kv: run_case(binary, *kv), table.items()))
    failed = [r["name"] for r in results if not r["ok"]]
    return {"ok": not failed, "failed": failed, "results": results}


def main():
    p = argparse.ArgumentParser(description="Check pilot-agent local memory")
    p.add_argument("binary")
    p.add_argument("--gaps", default="10,100")
    p.add_argument("--only")
    p.add_argument("--jobs", type=int, default=4)
    a = p.parse_args()
    try:
        gaps = [int(g) for g in a.gaps.split(",")]
    except ValueError:
        p.error("--gaps needs whole numbers, such as 10,100")
    if min(gaps) < 5 or a.jobs < 1:
        p.error("each gap must be at least 5 and --jobs at least 1")
    binary = Path(a.binary).resolve()
    if not os.access(binary, os.X_OK) or not binary.is_file():
        p.error("PILOT_AGENT is not an executable file")
    if a.only and a.only not in cases(gaps):
        p.error("unknown case, choose from: " + ", ".join(cases(gaps)))
    report = run_all(str(binary), gaps, a.only, a.jobs)
    print(json.dumps(report, ensure_ascii=False, indent=1))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
