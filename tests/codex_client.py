"""Exercise Codex's own MCP transport without sending a model prompt."""
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

root = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(dir=root / "target") as home:
    cmd = root / "scripts/mcp-demo.sh"
    Path(home, "config.toml").write_text(
        '[mcp_servers.pilot]\ncommand = ' + json.dumps(str(cmd)) + '\n')
    env = dict(os.environ, CODEX_HOME=home)
    with subprocess.Popen(["codex", "app-server"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, cwd=home, env=env, text=True) as proc:
        def rpc(method, params, n=None):
            msg = dict(method=method, params=params)
            if n is not None:
                msg["id"] = n
            print(json.dumps(msg), file=proc.stdin, flush=True)
            if n is None:
                return
            for raw in proc.stdout:
                reply = json.loads(raw)
                if reply.get("id") == n:
                    if "error" in reply:
                        raise RuntimeError(reply["error"])
                    return reply["result"]
            raise RuntimeError("Codex closed")

        try:
            rpc("initialize", {"clientInfo": {"name":"pilot_test","version":"1.0"},
                               "capabilities":{"experimentalApi":True}}, 1)
            rpc("initialized", {})
            thread = rpc("thread/start", {"ephemeral":True, "cwd":home,
                                          "approvalPolicy":"never","sandbox":"read-only"}, 2)
            tid = thread["thread"]["id"]
            def call(name, args, n):
                start = time.monotonic()
                res = rpc("mcpServer/tool/call", dict(threadId=tid, server="pilot",
                                                      tool=name, arguments=args), n)
                print(name, round((time.monotonic()-start)*1000,2), "ms",
                      res["content"][0]["text"], flush=True)
                assert not res.get("isError")
                path = root / "target" / f"codex-{n}.png"
                path.write_bytes(base64.b64decode(res["content"][1]["data"]))
                print(path, flush=True)
                return json.loads(res["content"][0]["text"])["frame_id"]

            frame = call("observe", {}, 3)
            for n in [4,5]:
                x,y = map(int, input("Button center x y > ").split())
                frame = call("act", dict(frame_id=frame, clicks=[dict(x=x,y=y)]), n)
        finally:
            proc.stdin.close()
            try:
                proc.wait(5)
            except subprocess.TimeoutExpired:
                proc.terminate()
