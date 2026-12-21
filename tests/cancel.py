"""Check the raw JSON-RPC stream under contention and cancellation."""
import json
import subprocess as sp
import time

with sp.Popen(["./scripts/mcp-demo.sh"], stdin=sp.PIPE, stdout=sp.PIPE, text=True) as p:
    def send(method, params, n=None):
        msg = dict(jsonrpc="2.0", method=method, params=params)
        if n is not None:
            msg["id"] = n
        print(json.dumps(msg), file=p.stdin, flush=True)

    def reply(n):
        r = json.loads(p.stdout.readline())
        assert r["id"] == n, (n, r["id"])
        return r

    send("initialize", {"protocolVersion":"2025-11-25"}, 1)
    assert "result" in reply(1)
    send("notifications/initialized", {})
    observe = {"name":"observe", "arguments":{}}
    send("tools/call", dict(name="observe",arguments={"fps":60}),2)
    frame = reply(2)["result"]["structuredContent"]["frame_id"]
    send("tools/call", dict(name="observe", arguments=dict(after_frame=frame, timeout_ms=8000)), 3)
    send("notifications/cancelled", {"requestId":77})
    send("tools/call", observe, 4)
    assert reply(4)["error"]["message"] == "busy"
    send("ping", {}, 5)
    assert reply(5)["result"] == {}
    start = time.monotonic()
    send("notifications/cancelled", {"requestId":3})
    for n in range(6, 100):
        time.sleep(.01)
        send("tools/call", observe, n)
        r = reply(n)
        if "result" in r:
            assert r["result"]["structuredContent"]["frame_id"] == frame+1
            break
        assert r["error"]["message"] == "busy"
    else:
        raise AssertionError("cancellation did not release worker")
    print("Cancelled and observed again in",round((time.monotonic()-start)*1000, 2),"ms")
    p.stdin.close()
    assert p.wait(3) == 0
