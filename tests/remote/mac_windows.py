"""Check the two built-in windows of a DesktopPilot --demo-session --demo-pair."""
import json
import subprocess
import sys

with subprocess.Popen(
    ["scripts/mac-live.sh", sys.argv[1], "--cli", "session"],
    text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
) as cli:
    def call(op, ok=True, **args):
        print(json.dumps(dict(op=op, **args)), file=cli.stdin, flush=True)
        data = json.loads(cli.stdout.readline())
        assert data["ok"] == ok, data.get("error")
        return data

    catalog = call("list_windows")
    assert catalog["scope"] == "demo" and len(catalog["windows"]) == 2
    first, second = catalog["windows"]
    assert first["pid"] == second["pid"] and first["xid"] != second["xid"]
    call("select_window", xid=first["xid"])
    before = call("observe")
    assert call("select_window", xid=4294967295, ok=False)["error"] == "window_not_listed"
    call("select_window", xid=second["xid"])
    assert call("invoke", frame=before["frame"], id="verify", ok=False)["error"] == "expired_frame"
    state = call("observe")
    assert state["window"]["xid"] == second["xid"] and state["stats"]["kind"] == "full"
    assert state["controls"][0]["parent"] is None
    assert all(c["parent"] == "root" for c in state["controls"][1:])
    ticket = next(c["name"] for c in state["controls"] if c["id"] == "ticket")
    call("set_text", id="field", value=ticket, frame=state["frame"])
    call("invoke", id="verify", frame=call("observe")["frame"])
    result = call("observe")
    assert any(c["name"] == "Verified" for c in result["controls"])
    print("Mac PID", first["pid"], "windows",first["xid"],second["xid"],result["stats"])
    assert result["stats"]["control_delta"]
    call("select_window", xid=first["xid"])
    assert call("observe")["window"]["xid"] == first["xid"]
    print("quit",file=cli.stdin,flush=True)
