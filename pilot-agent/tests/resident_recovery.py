"""Resume a CLI checkpoint in a fresh resident and query the durable state.
Usage: python3 -B pilot-agent/tests/resident_recovery.py target/release
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from adaptive_faults import DONE, TASK, events
from recovery_fields import Window, ID, VALUES


def test(directory, stop):
    with tempfile.TemporaryDirectory(prefix="resident-recovery-") as tmp:
        folder = Path(tmp)
        w = Window(directory / "pilot-agent", folder)
        try:
            w.learn()
            assert not w.problems, w.problems
            start = len(events(w.log))
            w.interrupt(stop, True)
            assert not w.problems, w.problems
            shutil.copy(directory / "pilot-resident", folder)
            check = dict(op="request_status", request_id=ID)
            auto = dict(op="auto", window=42, task=TASK, values=VALUES, request_id=ID,
                        role="label", anchor="Workspace", recover_fields=True)
            env = dict(os.environ, FAKE_PILOT_LOG=str(w.log), APP_STATE=str(w.state))
            cmds = [check, auto, check, auto, check]
            p = subprocess.run(["./pilot-resident", str(w.model.server_address[1]), "mock",
                                "--adaptive", "--skills", "skills", "--write"],
                               cwd=tmp, input="".join(json.dumps(c) + "\n" for c in cmds),
                               env=env, text=True, capture_output=True, timeout=15, check=True)
            before, result, after, repeat, final = map(json.loads, p.stdout.splitlines())
            assert not repeat["ok"] and after == final, p.stdout
            assert w.sent(start)[0] == DONE and w.app()["completed"], p.stdout
            assert len(w.model.bodies) == 1
            if stop == "drop:3":
                assert not result["ok"] and before == after
                assert after["status"] == "button_unconfirmed"
            else:
                assert before["status"] == "fields_pending_verification"
                assert after["status"] == "receipt_verified"
                assert result["ok"] and result["verified_fields"] == int(stop[-1])
                assert w.sent(start)[1] == DONE[:int(stop[-1])]
        finally:
            w.close()


if __name__ == "__main__":
    for i in range(1, 4):
        test(Path(sys.argv[1]), f"drop:{i}")
    print("PASS 3/3 CLI to resident recovery and checkpoint queries")
