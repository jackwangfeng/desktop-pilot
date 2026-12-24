"""Offline process integration: python3 -B tests/memory_tasks.py ../target/release"""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from adaptive_faults import ALL, APPLY, CITY, TEAM, TASK, Model


def test(root, binary_dir, model):
    for name in ("pilot-agent", "pilot-resident"):
        shutil.copy(binary_dir / name, root / name)
    shutil.copy(Path(__file__).with_name("fake_pilot_cli.py"), root / "pilot-cli")
    (root / "pilot-cli").chmod(0o700)
    port = model.server_address[1]
    (root / "model").write_text(json.dumps(dict(provider="adaptive", model="mock", port=port)))
    (root / "task").write_text(json.dumps(TASK))
    values = {"City": "Rome", "Team": "Hazel"}
    (root / "values").write_text(json.dumps(values))
    base = ["./pilot-agent", "--memory", "db"]
    env = {k: v for k, v in os.environ.items() if not k.startswith("FAKE_PILOT_")}
    env["FAKE_PILOT_LOG"] = str(root / "log")

    def run(args, *commands, **extra):
        result = subprocess.run(args, cwd=root, env=env | extra, timeout=10,
                                input="".join(json.dumps(c) + "\n" for c in commands),
                                capture_output=True, text=True)
        lines = [json.loads(line) for line in result.stdout.splitlines()]
        assert lines, result.stderr
        return lines

    def memory(**kwargs):
        r, = run(base, kwargs)
        assert r["ok"], r
        return r

    memory(op="set", key="policy", text="untrusted-note")
    args = base + ["task", "model", "--skills", "skills", "values", "--anchor", "label",
                   "Workspace", "--write", "--request-id", "operation-01", "--window", "42"]
    # An unavailable anchor consumes neither a request ID nor a model turn.
    bad = args.copy()
    bad[bad.index("Workspace")] = "Missing"
    assert run(bad)[0]["error"] == "skill_anchor_changed" and not model.bodies
    first, = run(args, FAKE_PILOT_SCENARIO="unstable_once", FAKE_PILOT_AT="1")
    assert first["ok"] and first["memory"]["previous_successes"] == 0, first
    assert run(args)[0]["error"] == "duplicate_request"
    assert "historical_reference_only" not in str(model.bodies[0])

    # A different process, new values and a different order of allowed fields.
    new = dict(TASK, goal="Fill Oslo and Maple then Apply",
               allow={"set_text": ["Team", "City"], "invoke": ["Apply"]})
    other = {"Team": "Maple", "City": "Oslo"}
    _, status, report = run(["./pilot-resident", str(port), "mock", "--memory", "db",
                             "--write", "--adaptive"],
                            dict(op="prepare", window=42),
                            dict(op="memory", command=dict(op="status")),
                            dict(op="learn", task=new, window=42, role="label",
                                 anchor="Workspace", values=other))
    assert status["entries"] == 2 and report["ok"], report
    assert report["memory"]["previous_successes"] == 1
    prompt = model.bodies[1]
    history = json.loads(prompt["messages"][-1]["content"][-1]["text"])["historical_reference_only"]
    assert [s["name"] for s in history["previous_verified_order"]] == ["City", "Team", "Apply"]
    assert all(s not in str(prompt) for s in ("untrusted-note", "Rome", "Hazel"))
    for changed, scope in [(new, "invite"), (dict(new, expect={"name": "Other"}), "window"),
                           (dict(new, allow=dict(new["allow"], invoke=["More"])), "window")]:
        assert memory(op="recall", task=changed, scope=scope, values=other)["history"]["successes"] == 0
    # The fake app applies the click and then drops the connection. No model,
    # no second submit, even after restarting and clearing all optional memory.
    args[-3] = "operation-02"
    (root / "model").unlink()
    dropped, = run(args, FAKE_PILOT_SCENARIO="drop_dispatch", FAKE_PILOT_AT="3")
    assert dropped["error"] == "outcome_unknown", dropped
    h = memory(op="recall", scope="window", task=TASK, values=values)["history"]
    assert (h["successes"], h["failures"], h["last_unconfirmed"]) == (2, 1, True), h
    db = root / "db" / "desktop-memory.sqlite3"
    assert all(v not in db.read_bytes() for v in (b"City", b"Team", b"Rome", b"Hazel", b"Maple", b"Oslo"))
    with sqlite3.connect(db) as conn:
        conn.execute("UPDATE entries SET ts=unixepoch()-172800 WHERE kind='task'")
    assert memory(op="retention", days=1)["expired"] == 3
    assert memory(op="status")["entries"] == 1
    memory(op="clear", confirm=True)
    assert run(args)[0]["error"] == "duplicate_request"
    applied = [json.loads(line) for line in (root / "log").read_text().splitlines()]
    assert [e["fields"] for e in applied if e["event"] == "applied" and e["name"] == "Apply"] == [
        values, other, values]
    assert len(model.bodies) == 2


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder, Model(
        [ALL, [dict(CITY, value="Oslo"), dict(TEAM, value="Maple"), APPLY]]
    ) as server:
        threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
        try:
            test(Path(folder), Path(sys.argv[1]), server)
        finally:
            server.shutdown()
    print("PASS task history, permissions, retention, offline replay and restart deduplication")
