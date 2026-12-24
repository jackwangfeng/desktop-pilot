"""Mac lab only. Drop real AX replies after application and resume the same form.
Run in the mac_task_memory.py bench with BIN_DIR and its previous output folder and path to the current FixtureApp.app.
"""
import json
import os
import shutil
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

from mac_routines import now
from mac_skills import FIELDS, run

# Record only operation types. The real pilot-cli owns the AX session.
PROXY = '''#!/usr/bin/env python3
import json,os,subprocess,sys,time
with subprocess.Popen([os.environ["HOST"],*sys.argv[1:]],stdin=-1,stdout=-1,text=True) as p:
    writes=0
    for line in sys.stdin:
        p.stdin.write(line)
        p.stdin.flush()
        if line.strip()=="quit":break
        reply=p.stdout.readline()
        op=json.loads(line)["op"]
        if op in ("set_text","invoke","verify_text"):
            with open("operations","a") as log:print(op,file=log)
            if op!="verify_text":
                writes+=1
                if writes==int(os.environ["DROP"]) and json.loads(reply)["ok"]:
                    if os.environ["MODE"]=="kill":
                        open("applied","w").close()
                        # No reply while the test harness kills its child.
                        sys.stdin.readline()
                    break
        print(reply,end="",flush=True)
'''

binary = Path(sys.argv[1]).resolve()
seed = Path(sys.argv[2]).resolve()
root = Path(tempfile.mkdtemp(prefix="recheck-")).resolve()
print(root, flush=True)
shutil.copy(binary / "pilot-agent", root)
(root / "pilot-cli").write_text(PROXY)
(root / "pilot-cli").chmod(0o700)
shutil.copytree(seed / "shared", root / "catalog")


def execute(kind, mode, out, i, port, xid):
    fields = FIELDS[kind]
    args = [root / "pilot-agent", seed / kind / "task", "offline", "--skills", root / "catalog",
            seed / kind / "values", "--anchor", "label", fields[0], "--write", "--request-id",
            f"{mode}-{kind}-{i}", "--recover-fields", "--window", xid]
    start = now()
    responses = []
    statuses = []
    for drop in (i, 0, 0):
        env = dict(os.environ, MODE=mode, DROP=str(drop), HOST=str(binary / "pilot-cli"))
        if mode == "kill" and drop:
            with sp.Popen(args, cwd=out, env=env, text=True, stdout=sp.PIPE) as child:
                deadline = time.monotonic() + 15
                while child.poll() is None and not (out / "applied").exists() and time.monotonic() < deadline:
                    time.sleep(0.005)
                if child.poll() is None:
                    child.kill()
                assert child.wait(timeout=5) == -9 and (out / "applied").exists()
                responses.append({"error": "sigkill"})
        else:
            r = sp.run(args, cwd=out, env=env, text=True, capture_output=True, timeout=35)
            responses.append(json.loads(r.stdout))
        status = sp.check_output([root / "pilot-agent", "--skills", root / "catalog",
                                  "--request-status", f"{mode}-{kind}-{i}"])
        statuses.append(json.loads(status)["status"])
        if mode == "conflict" and drop:
            stamp = out / f"{i}{mode}.events"
            Path(str(stamp) + ".edit").touch()
            for _ in range(100):
                if stamp.exists():
                    break
                time.sleep(0.02)
    first, second, third = responses
    (out / "reports").write_text(json.dumps(responses))
    ops = (out / "operations").read_text().splitlines() if (out / "operations").exists() else []
    expected = ["set_text"] * len(fields) + ["invoke"]
    expected_status = "fields_pending_verification" if i <= len(fields) else "button_unconfirmed"
    final = "receipt_verified" if i <= len(fields) and mode != "conflict" else expected_status
    if mode == "conflict":
        expected = ["set_text"] * i + ["verify_text"] * 2
        recovered = second.get("error") == third.get("error") == "stale_controls"
    elif i <= len(fields):
        expected[i:i] = ["verify_text"] * i
        recovered = second["ok"] and second["verified_fields"] == i
    else:
        recovered = not second["ok"]
    ok = first.get("error") == ("sigkill" if mode == "kill" else "outcome_unknown") and recovered and not third["ok"] and ops == expected
    ok &= statuses == [expected_status, final, final]
    print("fault", json.dumps(dict(kind=kind, mode=mode, drop=i, ops=ops, statuses=statuses,
          errors=[r.get("error") for r in responses], checked=second.get("verified_fields"))), flush=True)
    return start, None, second, 0, ok


def conflict(stamp, kind, start, value):
    rows = stamp.read_text().splitlines() if stamp.exists() else []
    expected = "Changed by application|" + ("松江|" if kind == "Triple" else "")
    return (len(rows) == 1 and rows[0].split(" ", 2)[1:] == ["Edited", expected]), None


fixture = Path(sys.argv[3]).resolve()
os.environ["FLOW_RECOVERY_TEST"] = "1"
passed = True
for kind in ("Form", "Triple"):
    for mode in ("recover", "kill"):
        for i in range(1, len(FIELDS[kind]) + 2):
            out = root / f"{mode}-{kind}-{i}"
            out.mkdir()
            values = json.loads((seed / kind / "values").read_text())
            passed &= run(kind, mode, out, i, 0, fixture,
                          executor=execute, expected_value="|".join(values[f] for f in FIELDS[kind]))
    out = root / (kind + "-conflict")
    out.mkdir()
    passed &= run(kind, "conflict", out, len(FIELDS[kind]) - 1, 0, fixture, executor=execute, check=conflict)
sys.exit(0 if passed else 1)
