"""Negative checks for macOS native-pool. Only target the isolated test window."""
import json
from pathlib import Path
import subprocess as sp
import sys
from mac_three import trial, CLI, cases, send


def probe(pid, case, mode, stack):
    xid, = [w["xid"] for w in json.loads(sp.check_output(
        [CLI, "--app", "list_windows"], timeout=5))["windows"]
        if w["pid"] == pid and w["title"] == "FixtureApp"]
    for write in (False, True):
        args = [sys.argv[1], "--local", "native-pool"]
        if write:
            args.append("--write")
        proc = stack.enter_context(sp.Popen(args + ["session"], stdin=sp.PIPE,
                                             stdout=sp.PIPE, text=True))
        stack.callback(proc.stdin.close)

        def ask(op, **kw):
            return json.loads(send(proc, json.dumps(dict(op=op, **kw))))

        def bind():
            assert ask("route", xid=xid, pid=pid, title="FixtureApp")["ok"]

        assert ask("ready")["ok"]
        for arg in (dict(pid=pid, title="Wrong"),dict(pid=pid+1,title="FixtureApp")):
            assert not ask("route", xid=xid, **arg)["ok"]
            assert not ask("observe", controls_only=True)["ok"]
        bind()
        assert not ask("observe", image=True)["ok"]
        bind()
        snap=ask("observe", controls_only=True)
        assert snap["ok"] and snap["window"]["pid"]==pid
        button, = [c for c in snap["controls"] if c["name"]==case["actions"][0]
                   and "invoke" in c["actions"]]
        if write:
            assert ask("handoff")["released"]
            bind()
            reason="expired_frame"
        else:
            reason="read_only"
        assert ask("invoke", frame=snap["frame"], id=button["id"])["error"]==reason
        assert not ask("observe", controls_only=True)["ok"]
        print(reason, "verified", flush=True)
        bind()
        before = ask("observe", controls_only=True)
        assert before["ok"]
        if write:
            # Same label, two editable fields. No arbitrary first-match writes.
            matches = [c for c in before["controls"] if c["name"]=="Duplicate"
                       and "set_text" in c["actions"]]
            assert len(matches)==2
            ambiguous = ask("perform_named", action="set_text", name="Duplicate", value="Test")
            assert ambiguous["error"]=="ambiguous_control", ambiguous
            assert not ask("observe", controls_only=True)["ok"]
            bind()
            before = ask("observe", controls_only=True)
            assert before["ok"]
            missing = ask("perform_named", action="invoke", name="Nonexistent choice")
            assert missing["error"] == "control_not_ready", missing
            current, = [c for c in before["controls"] if c["name"]==case["actions"][0]
                        and "invoke" in c["actions"]]
            old = ask("invoke", frame=before["frame"], id=current["id"])
            assert not old["ok"]
            bind()
            rejected = ask("perform_named", action="invoke", name=case["actions"][0], target=pid)
            assert rejected["error"] == "invalid_action"
        else:
            rejected = ask("perform_named", action="invoke", name=case["actions"][0])
            assert rejected["error"] == "read_only"
        assert not ask("observe", controls_only=True)["ok"]
        print("named guards verified", write, flush=True)
    return 0., 0.


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("assertions required")
    root=Path(sys.argv[2]).resolve()
    root.mkdir(mode=0o700)
    case = next(cases(17))
    case.update(fields=["Duplicate","Duplicate"], values=["",""])
    result=trial(root, 0, case, "negative", probe)
    assert not result["error"] and not (root/"0-negative.events").exists()
    print("zero button events")
