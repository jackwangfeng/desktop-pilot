"""Synthetic loopback transports only. No SSH or desktop access."""

import asyncio
import importlib.util
import json
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/windows-live.py"
SPEC = importlib.util.spec_from_file_location("windows_proxy", SCRIPT)
proxy = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(proxy)
TOKEN = "aB09" * 16


class Endpoints(unittest.TestCase):
    def test_local_only(self):
        self.assertEqual(
            proxy.endpoint(f"pilot://127.0.0.1:65535#{TOKEN}"), (65535, TOKEN)
        )
        for bad in [
            "localhost:1",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "127.0.0.1:001",
            "127.0.0.1:1?x",
            "127.0.0.1:1/",
            "127.0.0.1:1@127.0.0.1:2",
            "192.0.2.1:2",
        ]:
            with self.assertRaises(ValueError) as err:
                proxy.endpoint(f"pilot://{bad}#{TOKEN}")
            self.assertNotIn(TOKEN, str(err.exception))
        for suffix in [TOKEN + "\n", TOKEN[:-1], "z" * 64]:
            with self.assertRaises(ValueError):
                proxy.endpoint("pilot://127.0.0.1:5#" + suffix)


class Transport(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.requests = []
        self.closed = asyncio.Event()
        self.response = b'{"ok":true}\n'

        async def fake(reader, writer):
            try:
                while line := await reader.readline():
                    self.requests.append(json.loads(line))
                    writer.write(self.response)
                    await writer.drain()
            finally:
                writer.close()
                self.closed.set()

        server = await asyncio.start_server(fake, "127.0.0.1", 0)
        self.port = server.sockets[0].getsockname()[1]
        self.addAsyncCleanup(server.wait_closed)
        self.addCleanup(server.close)

    async def child(self, *args):
        env = {**os.environ, "PILOT_URL": f"pilot://127.0.0.1:{self.port}#{TOKEN}"}
        child = await asyncio.create_subprocess_exec(
            sys.executable,
            SCRIPT,
            *args,
            env=env,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )

        async def cleanup():
            if child.returncode is None:
                child.kill()
                await child.wait()

        self.addAsyncCleanup(cleanup)
        return child

    async def test_private_web_socket_and_cleanup(self):
        # The synthetic gateway attempts an action and tries to override the token.
        code = """
import socket,sys,os,json
assert 'PILOT_URL' not in os.environ
assert os.stat(sys.argv[1]).st_mode & 0o777 == 0o600
s=socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f=s.makefile('rwb')
for msg in [b'{"op":"focus_window"}',b'{"op":"live","base":null,"token":"x","op2":"invoke"}']:
 f.write(msg+bytes([10]));f.flush()
 assert json.loads(f.readline()) == ({"ok":False,"error":"read_only"} if b"focus_window" in msg else {"ok":True})
sys.exit(7)
"""
        paths = []

        def mock_command(args, path):
            self.assertEqual(path.parent.stat().st_mode & 0o777, 0o700)
            paths.append(path)
            return [sys.executable, "-c", code, path]

        with patch.object(proxy, "command", mock_command):
            result = await asyncio.wait_for(proxy.run(["--web"], self.port, TOKEN), 5)
        self.assertEqual(result, 7)
        self.assertEqual(self.requests, [{"op": "live", "base": None, "token": TOKEN}])
        self.assertFalse(paths[0].parent.exists())
        await asyncio.wait_for(self.closed.wait(), 1)

    @unittest.skipUnless(
        (ROOT / "target/release/pilot-cli").exists(), "build pilot-cli first"
    )
    async def test_cli(self):
        child = await self.child("--cli", "session")
        out, err = await asyncio.wait_for(
            child.communicate(b'{"op":"list_windows"}\n{"op":"focus_window"}\n'), 5
        )
        self.assertNotIn(TOKEN.encode(), out + err)
        self.assertEqual(child.returncode, 0)
        self.assertEqual(
            [json.loads(line) for line in out.splitlines()], [{"ok": True}] * 2
        )
        self.assertEqual(
            self.requests,
            [{"op": op, "token": TOKEN} for op in ("list_windows", "focus_window")],
        )
        await asyncio.wait_for(self.closed.wait(), 2)

    @unittest.skipUnless(
        (ROOT / "target/release/pilot-cli").exists(), "build pilot-cli first"
    )
    async def test_server_echo_is_never_printed(self):
        self.response = json.dumps({"ok": False, "error": TOKEN}).encode() + b"\n"
        child = await self.child("--cli", "list_windows")
        out, err = await asyncio.wait_for(child.communicate(), 5)
        self.assertNotIn(TOKEN.encode(), out + err)
        self.assertNotEqual(child.returncode, 0)
        self.assertEqual(len(self.requests), 1)

    @unittest.skipUnless(
        (ROOT / "target/release/pilot-mcp").exists(), "build pilot-mcp first"
    )
    async def test_mcp(self):
        child = await self.child("--mcp")
        messages = [
            {
                "id": 1,
                "method": "initialize",
                "params": {"protocolVersion": "2025-11-25"},
            },
            {"method": "notifications/initialized"},
            {
                "id": 2,
                "method": "tools/call",
                "params": {"name": "remote_list_windows", "arguments": {}},
            },
        ]
        wire = b"".join(
            json.dumps(dict(message, jsonrpc="2.0")).encode() + b"\n"
            for message in messages
        )
        out, err = await asyncio.wait_for(child.communicate(wire), 5)
        self.assertEqual(child.returncode, 0)
        self.assertNotIn(TOKEN.encode(), out + err)
        self.assertEqual(
            json.loads(out.splitlines()[-1])["result"]["structuredContent"],
            {"ok": True},
        )
        self.assertEqual(self.requests, [{"op": "list_windows", "token": TOKEN}])
        await asyncio.wait_for(self.closed.wait(), 2)

    @unittest.skipUnless(
        (ROOT / "target/release/pilot-cli").exists(), "build pilot-cli first"
    )
    async def test_terminate(self):
        child = await self.child("--cli", "session")
        child.stdin.write(b'{"op":"list_windows"}\n')
        await child.stdin.drain()
        self.assertEqual(
            json.loads(await asyncio.wait_for(child.stdout.readline(), 3)), {"ok": True}
        )
        child.terminate()
        await asyncio.wait_for(child.wait(), 4)
        await asyncio.wait_for(self.closed.wait(), 2)
        self.assertEqual(await child.stdout.read(), b"")
