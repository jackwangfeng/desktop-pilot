"""Live BW test on the isolated alternating-button fixture."""

import json
import subprocess as sp

with sp.Popen(
    ["./scripts/mcp-demo.sh", "--bw"], stdin=sp.PIPE, stdout=sp.PIPE, text=True
) as p:

    def send(method, params, n=None):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if n is not None:
            msg["id"] = n
        print(json.dumps(msg), file=p.stdin, flush=True)

    def reply(n):
        r = json.loads(p.stdout.readline())
        assert r["id"] == n, (n, r["id"])
        return r

    send("initialize", {"protocolVersion": "2025-11-25"}, 1)
    assert "result" in reply(1)
    send("notifications/initialized", {})
    send("tools/list", {}, 2)
    assert "bw_run" in [tool["name"] for tool in reply(2)["result"]["tools"]]
    send("tools/call", {"name": "bw_run", "arguments": {}}, 3)
    result = reply(3)["result"]
    data = json.loads(result["content"][0]["text"])
    print(json.dumps(data))
    assert not result["isError"]
    assert sorted(t["prediction"] for t in data["steps"]) == ["LEFT", "RIGHT"]
    assert all(t["verified"] for t in data["steps"])
    p.stdin.close()
    assert p.wait(3) == 0
