"""Self-test: a fake agent must pass route_checks, and each planted bug must be caught."""

import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import route_checks

FAKE = r'''
import hashlib, json, os, subprocess, sys
BUG = "@BUG@"
here = os.path.dirname(os.path.abspath(__file__))
class Fail(Exception): pass
class Cli:
    def __init__(self, mode, write):
        self.p = subprocess.Popen([here + "/pilot-cli", "--app", mode, "42"] + ["--write"] * write + ["session"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    def ask(self, **req):
        try:
            self.p.stdin.write(json.dumps(req) + "\n"); self.p.stdin.flush()
            r = json.loads(self.p.stdout.readline())
        except (OSError, ValueError): raise Fail("cli_unavailable")
        if r.get("ok") is not True: raise Fail(r.get("error"))
        return r
    def close(self):
        self.p.kill(); self.p.wait()
def route(cli):
    r = cli.ask(op="route")
    if BUG != "no_validation" and (r.get("xid") != 42 or r.get("scope") not in ("web", "application") or len(r.get("context", "")) != 44):
        raise Fail("invalid_route")
    fields = [k for k in ("scope", "xid", "context", "pid", "process_started", "title") if BUG != "key_omits_" + k]
    return r["scope"], hashlib.sha256(json.dumps([r.get(k) for k in fields]).encode()).hexdigest()
def act(a, mode, retry=False):
    limited = {"--images", "--background", "--recover-fields"} & set(a)
    if limited and BUG != "late_mode_check" and not (BUG == "auto_drops_flags" and mode == "auto"):
        raise Fail("unsupported_web_mode")
    cli = Cli(mode, True); sent = False
    try:
        scope, key = route(cli)
        if BUG != "ignores_key" and key != a[a.index("--target-key") + 1]: raise Fail("target_changed")
        if limited and BUG == "late_mode_check": raise Fail("unsupported_web_mode")
        for op, i in (("set_text", "c"), ("invoke", "a")):
            f = cli.ask(op="observe")["frame"]
            cli.ask(op=op, id=i, frame=f, **({"value": "Oslo"} if i == "c" else {}))
            sent = op == "invoke"
            if BUG == "double_submit" and sent:
                f = cli.ask(op="observe")["frame"]; cli.ask(op=op, id=i, frame=f)
        cli.ask(op="observe")
        return {"ok": True, "capabilities": {"scope": scope}}
    except Fail as e:
        if BUG == "relaunch" and not retry and not sent: return act(a, mode, True)
        if BUG == "relaunch_after_submit" and not retry and sent: return act(a, mode, True)
        if sent and BUG != "raw_error_after_submit": raise Fail("outcome_unknown")
        raise
    finally: cli.close()
def main():
    a = sys.argv[1:]
    if BUG == "rejects_all" and a[0] != "--inspect-window": raise Fail("unsupported_web_mode")
    if a[0] == "--inspect-window":
        cli = Cli("auto", BUG == "inspect_writable")
        try:
            scope, key = route(cli)
        finally: cli.close()
        return {"ok": True, "scope": scope, "target_key": key}
    mode = "auto" if a[-2] == "--auto-window" or BUG == "web_uses_auto" else "web-only"
    return act(a, mode)
try: out = main()
except Fail as e: out = {"ok": False, "error": str(e)}
print(json.dumps(out)); sys.exit(out["ok"] is not True)
'''

# Planted bug -> prefix of a case that has to catch it.
BUGS = {
    "rejects_all": "0 valid run",
    "inspect_writable": "0 key",
    "web_uses_auto": "0 valid run --web-window",
    "double_submit": "0 valid run",
    "ignores_key": "2 context",
    "key_omits_context": "2 context",
    "key_omits_title": "2 title",
    "key_omits_pid": "2 pid",
    "key_omits_process_started": "2 process_started",
    "key_omits_scope": "2 web became application",
    "auto_drops_flags": "4 --images --auto-window",
    "late_mode_check": "4 --recover-fields",
    "raw_error_after_submit": "5 submit then window_changed",
    "relaunch_after_submit": "5 submit then window_changed",
    "relaunch": "6 route invalid_action",
    "no_validation": "6 inspect wrong_xid",
}


def trial(bug):
    with tempfile.TemporaryDirectory(prefix="route-fake-") as tmp:
        agent = Path(tmp) / "pilot-agent"
        agent.write_text(f"#!{sys.executable}\n" + FAKE.replace("@BUG@", bug))
        agent.chmod(0o755)
        return {n: p for n, p in route_checks.check(agent, 4).items() if p}


def main():
    names = ["", *BUGS]
    with ThreadPoolExecutor(4) as pool:
        results = dict(zip(names, pool.map(trial, names)))
    bad = 0
    for bug, failures in results.items():
        good = any(n.startswith(BUGS[bug]) for n in failures) if bug else not failures
        bad += not good
        print("ok  " if good else "FAIL", bug or "correct agent", f"{len(failures)} failing cases",
              next((p for n, p in failures.items() if bug and n.startswith(BUGS[bug])), "")[:130])
        if not good:
            print("    ", list(failures.items())[:4])
    print(f"{len(names) - bad}/{len(names)} as expected, {len(route_checks.CASES)} cases each")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
