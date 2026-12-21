"""Exercise opt-in, malformed replies, disconnects and timeout without a network."""

import json
import os
import subprocess
import tempfile
from pathlib import Path


def run(flag, stub, expected):
    with tempfile.TemporaryDirectory() as d:
        ssh = Path(d) / "ssh"
        ssh.write_text("#!/bin/sh\nread -r request\n" + stub + "\n")
        ssh.chmod(0o700)
        messages = [
            ("initialize", {"protocolVersion": "2025-11-25"}),
            ("notifications/initialized", {}),
            ("tools/call", {"name": "bw_run", "arguments": {"timeout_ms": 400}}),
        ]
        data = ""
        for i, (method, params) in enumerate(messages):
            msg = {"jsonrpc": "2.0", "method": method, "params": params}
            if i != 1:
                msg["id"] = i
            data += json.dumps(msg) + "\n"
        with subprocess.Popen(
            ["scripts/mcp-demo.sh", *flag],
            env=dict(os.environ, PATH=d + ":" + os.environ["PATH"]),
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        ) as p:
            p.stdin.write(data)
            p.stdin.flush()
            assert "result" in json.loads(p.stdout.readline())
            reply = json.loads(p.stdout.readline())
            p.stdin.close()
            assert p.wait(2) == 0
        if not flag:
            assert reply["error"]["message"] == "unknown tool"
        else:
            result = reply["result"]
            meta = json.loads(result["content"][0]["text"])
            assert (
                result["isError"] and meta["error"] == expected and not meta["steps"]
            ), meta
        print(expected)


run([], "exit 1", "disabled")
run(["--bw"], "exit 1", "bw_disconnected")
run(["--bw"], "echo invalid", "bw_bad_reply")
run(["--bw"], """echo '{"text":"execute"}'""", "bw_unrecognized")
run(["--bw"], "exec sleep 10", "total_timeout")
