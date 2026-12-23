"""Two visible test apps inside an isolated Xvfb display. Never use a real desktop."""
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack


def run(ip, writable):
    assert os.environ.get("PILOT_TEST_XVFB") == os.environ["DISPLAY"]
    with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
        def launch(*args):
            child = stack.enter_context(sp.Popen(
                args, stdin=sp.PIPE, stdout=sp.PIPE, text=True,
                env=dict(os.environ, RUN=folder, PILOT_TEST_DELAY_RECEIPT="1")))
            stack.callback(child.terminate)
            return child

        def app(path, *args):
            child = launch(sys.executable, path, *args)
            return sp.check_output(["xdotool", "search", "--sync", "--onlyvisible",
                                    "--pid", str(child.pid)], timeout=6, text=True).splitlines()[0]

        xid = app("tests/remote/gtk_panel.py")
        app("web-live/wasm/tests/ai_multi_gtk.py", "receiver")
        time.sleep(.5)
        host = launch(sys.executable, "scripts/remote_controls.py", xid,
                      "Remote GTK console", "--direct-ai", ip, "--ai-visible-windows",
                      *(["--allow-actions"] if writable else []))
        invitation = host.stdout.readline().strip()
        assert invitation.startswith("pilot+ai://")
        cli = launch("target/release/pilot-cli", "--invite-stdin", "session")
        print(invitation, file=cli.stdin)

        def call(op, expected=None, **args):
            print(json.dumps(dict(op=op, **args)), file=cli.stdin, flush=True)
            reply = json.loads(cli.stdout.readline())
            assert reply["ok"] == (expected is None) and reply.get("error") == expected, (
                op, reply.get("error"))
            return reply

        def windows():
            result = call("list_windows")
            assert result["scope"] == "desktop" and result["writable"] == writable
            assert all(set(w) == {"xid","title","rect"} for w in result["windows"])
            return {w["title"]:w["xid"] for w in result["windows"]}

        call("observe", "select_window_required", controls_only=True)
        previous = windows()
        items = windows()
        call("select_window", "window_not_listed", xid=previous["Remote GTK console"])
        call("select_window", xid=items["Remote GTK console"])
        source = call("observe", controls_only=True)
        assert source["window"]["xid"] == items["Remote GTK console"]
        number, = [c["name"] for c in source["controls"] if re.fullmatch(r"[0-9]{6}", c["name"])]
        call("select_window", xid=items["Ticket inbox"])
        call("set_text", "expired_frame", id="c0", frame=source["frame"], value=number)
        view = call("observe", controls_only=True)
        if not writable:
            assert not any(c["actions"] for c in view["controls"])
            assert call("handoff")["revoked"]
            print("Read-only, redaction and handoff OK")
            return

        field, = [c for c in view["controls"] if c["name"] == "Incoming ticket"]
        call("wait_event", "timeout", frame=view["frame"], timeout_ms=120)
        call("set_text", "expired_frame", id=field["id"], frame=view["frame"], value=number)
        view = call("observe", controls_only=True)
        field, = [c for c in view["controls"] if c["name"] == "Incoming ticket"]
        call("set_text", frame=view["frame"], id=field["id"], value=number)
        view = call("observe", image=True)
        button, = [c for c in view["controls"] if c["name"] == "Store ticket"]
        # A delayed receipt simulates an application-side event after the action.
        call("invoke", frame=view["frame"], id=button["id"])
        initial = call("observe", controls_only=True)
        reply = call("wait_event", frame=initial["frame"], timeout_ms=2500)
        assert reply["event"] == "controls_changed" and reply["stats"]["video_bytes"] == 0
        assert any(c["name"] == "Stored " + number for c in reply["controls"])
        call("invoke", "expired_frame", frame=view["frame"], id=button["id"])
        assert (Path(folder) / "inbox").read_text().splitlines() == [number]
        assert call("handoff")["revoked"]
        print("One grant, two real GTK apps, one receipt, event delivery and handoff OK")


if __name__ == "__main__":
    run(sys.argv[1], False)
    run(sys.argv[1], True)
