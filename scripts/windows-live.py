#!/usr/bin/env python3
"""Run a local client against Windows via an already established SSH -L tunnel.

Set PILOT_URL in the environment. Never supply a remote token as a CLI argument.
"""

import asyncio
import json
import os
import re
import signal
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
USAGE = "usage: scripts/windows-live.py --cli [session|list_windows|observe [new.png]] | --mcp | --web"
MAX_FRAME = 32 * 1024 * 1024


def endpoint(url):
    match = re.fullmatch(
        r"pilot://127\.0\.0\.1:([1-9][0-9]{0,4})#([0-9a-fA-F]{64})", url
    )
    if not match or int(match[1]) > 65535:
        raise ValueError("Invalid PILOT_URL. Use the forwarded IPv4 loopback endpoint.")
    return int(match[1]), match[2]


def command(args, path):
    folder = ROOT / "target/release"
    if args == ["--web"]:
        return [folder / "pilot-gateway", path, ROOT / "viewer/build/web"]
    if args == ["--mcp"]:
        return [folder / "pilot-mcp", path]
    if args[:1] == ["--cli"] and (
        args[1:] in ([], ["list_windows"], ["session"])
        or args[1:2] == ["observe"]
        and len(args) <= 3
    ):
        return [folder / "pilot-cli", path, *args[1:]]
    raise ValueError(USAGE)


async def relay(reader, writer, port, token, readonly):
    remote = None
    try:
        while line := await reader.readline():
            if len(line) > 8192 or not line.endswith(b"\n"):
                return
            req = json.loads(line)
            if not isinstance(req, dict):
                return
            if readonly:
                # Do not relay arbitrary gateway fields, even to a writable endpoint.
                base = req.get("base")
                if req.get("op") != "live" or (
                    base is not None
                    and (type(base) is not int or not 0 <= base < 2**64)
                ):
                    writer.write(b'{"ok":false,"error":"read_only"}\n')
                    await writer.drain()
                    continue
                req = {"op": "live", "base": base}
            req["token"] = token
            payload = (
                json.dumps(
                    req, ensure_ascii=False, separators=(",", ":"), allow_nan=False
                ).encode()
                + b"\n"
            )
            if len(payload) > 8192:
                return
            async with asyncio.timeout(8):
                if remote is None:
                    upstream, remote = await asyncio.open_connection(
                        "127.0.0.1", port, limit=MAX_FRAME
                    )
                remote.write(payload)
                await remote.drain()
                response = await upstream.readline()
                if not response.endswith(b"\n") or len(response) > MAX_FRAME:
                    return
                # Fail closed on credential echoes (including JSON unicode escapes).
                if token.encode() in response or (
                    b"\\u" in response and token in json.dumps(json.loads(response))
                ):
                    return
                writer.write(response)
                await writer.drain()
    except (OSError, ValueError, RecursionError):
        # Never surface packet fragments, exception details or credential-bearing URLs.
        return
    finally:
        if remote is not None:
            remote.close()
        writer.close()


async def run(args, port, token):
    tasks = set()

    def accept(reader, writer):
        task = asyncio.create_task(
            relay(reader, writer, port, token, args == ["--web"])
        )
        tasks.add(task)
        task.add_done_callback(tasks.discard)

    loop = asyncio.get_running_loop()
    owner = asyncio.current_task()
    with tempfile.TemporaryDirectory(prefix="dp-win-", dir="/tmp") as tmp:
        path = Path(tmp) / "live.sock"
        argv = command(args, path)
        child = None
        server = await asyncio.start_unix_server(accept, path, limit=8192)
        try:
            path.chmod(0o600)
            child = await asyncio.create_subprocess_exec(
                *argv, env={k: v for k, v in os.environ.items() if k != "PILOT_URL"}
            )
            for sig in (signal.SIGTERM, signal.SIGHUP):
                loop.add_signal_handler(sig, owner.cancel)
            return await child.wait()
        finally:
            for sig in (signal.SIGTERM, signal.SIGHUP):
                loop.remove_signal_handler(sig)
            server.close()
            active = list(tasks)
            for task in active:
                task.cancel()
            await asyncio.gather(*active, return_exceptions=True)
            await server.wait_closed()
            if child is not None and child.returncode is None:
                try:
                    child.terminate()
                    await asyncio.wait_for(child.wait(), 2)
                except TimeoutError:
                    child.kill()
                    await child.wait()
                except ProcessLookupError:
                    await child.wait()


def main(args):
    if args == ["--help"]:
        print(USAGE)
        return 0
    try:
        port, token = endpoint(os.environ.pop("PILOT_URL", ""))
        return asyncio.run(run(args, port, token))
    except ValueError as exc:
        print(exc, file=sys.stderr)
        return 2
    except OSError:
        print(
            "Cannot launch local client. Check the release binaries and socket permissions.",
            file=sys.stderr,
        )
        return 1
    except (KeyboardInterrupt, asyncio.CancelledError):
        return 130


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
