"""Thread-scoped local control for a live --guide process. No daemon or credential store."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import stat
import sys

TEXT = ("type", "type_and_enter", "paste")
COMMANDS = ("look", "status", "quit", "send", *TEXT)


def directory():
    thread = os.environ.get("CODEX_THREAD_ID")
    if os.name != "posix" or not thread:
        return None
    scope = hashlib.sha256(thread.encode()).hexdigest()[:24]
    root = Path(f"/tmp/dp-guide-{os.getuid()}-{scope}")
    root.mkdir(mode=0o700, exist_ok=True)
    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Unsafe guide session directory")
    return root


def emit(reply):
    print(json.dumps(reply, ensure_ascii=False, separators=(",", ":")), flush=True)
    return 0 if reply.get("ok") else 1


def query(path, request):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2 if request["op"] == "status" else 25)
        try:
            client.connect(str(path))
        except (FileNotFoundError, ConnectionRefusedError):
            return dict(ok=False, error="session_closed", dispatched=False)
        try:
            client.sendall(json.dumps(request, ensure_ascii=False).encode() + b"\n")
            with client.makefile("rb") as stream:
                return json.loads(stream.readline(8 << 20))
        except (OSError, ValueError):
            if request["op"] in ("status", "look"):
                return dict(ok=False, dp_session=path.stem, error="session_unavailable",
                            next="Check the original guide. Do not start a duplicate connection.")
            return dict(ok=False, outcome_unknown=True, execution="unknown",
                        next="Inspect the desktop. Do not replay or start a duplicate connection.")


def manage(argv):
    parser = argparse.ArgumentParser(prog="desktop-pilot session", allow_abbrev=False,
        description="Reuse this Codex thread's open guide. Send one command or literal text on stdin.")
    parser.add_argument("op", choices=("list", *COMMANDS))
    parser.add_argument("view", nargs="?", help="Required for type, type_and_enter and paste")
    parser.add_argument("--id", help="DP session string from list, never a PID or Codex session number")
    args = parser.parse_args(argv)
    root = directory()
    if not root:
        raise ValueError("Requires a POSIX Codex thread. Otherwise use the original guide stdin.")
    if (args.op in TEXT) != bool(args.view):
        parser.error("Use VIEW only for type, type_and_enter or paste")
    if args.id and not re.fullmatch("dp-[0-9a-f]{16}", args.id):
        parser.error("Use a dp- ID from desktop-pilot session list. Never use kill.")
    if args.op == "list":
        sessions = [query(p, {"op": "status"}) for p in sorted(root.glob("dp-*.sock"))]
        return emit(dict(ok=True, sessions=[s for s in sessions if s.get("error") != "session_closed"]))
    paths = [root / (args.id + ".sock")] if args.id else list(root.glob("dp-*.sock"))
    if len(paths) != 1:
        return emit(dict(ok=False, error="select_session", dispatched=False,
                         next="Run desktop-pilot session list. Use --id dp-... for the intended target."))
    req = dict(op=args.op)
    if args.op in TEXT or args.op == "send":
        if sys.stdin.isatty():
            parser.error("Pipe literal text or use a quoted heredoc")
        value = sys.stdin.buffer.read(8193)
        if len(value) > 8192:
            parser.error("Input exceeds 8192 bytes")
        req.update(text=value.decode("utf-8").removesuffix("\n").removesuffix("\r"), view=args.view)
    return emit(query(paths[0], req))


class GuideSession:
    def __init__(self, opts):
        self.address = opts.address
        self.listener = self.client = self.reused = self.path = None
        self.root = directory() if opts.guide else None
        if self.root:
            scope = json.dumps([opts.address, opts.pin.lower(), opts.via, opts.write])
            self.name = "dp-" + hashlib.sha256(scope.encode()).hexdigest()[:16]

    def __enter__(self):
        if not self.root:
            return self
        import fcntl
        self.lock = (self.root / (self.name + ".lock")).open("a")
        path = self.root / (self.name + ".sock")
        try:
            fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self.lock.close()
            self.lock = None
            self.reused = query(path, dict(op="look"))
            self.reused.update(reused=self.reused.get("ok") is True, dp_session=self.name,
                session_hint="Use desktop-pilot session look or send --id " + self.name + ". No new login.")
            return self
        path.unlink(missing_ok=True)
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(path))
        self.path = path
        self.listener.listen(4)
        return self

    def __exit__(self, *exc):
        if self.client:
            self.client.close()
        if self.listener:
            self.listener.close()
            self.path.unlink(missing_ok=True)
            self.lock.close()

    def receive(self):
        self.client, _ = self.listener.accept()
        self.client.settimeout(2)
        try:
            with self.client.makefile("rb") as stream:
                req = json.loads(stream.readline(65537))
            if isinstance(req, dict) and req.get("op") in COMMANDS:
                return req
        except (OSError, ValueError):
            pass
        return {"op": "invalid"}

    def reply(self, shot):
        if self.listener:
            shot = dict(dp_session=self.name, address=self.address, **shot)
        if not self.client:
            emit(shot)
            return
        with self.client as conn:
            self.client = None
            try:
                conn.sendall(json.dumps(shot, ensure_ascii=False).encode() + b"\n")
            except OSError:
                # A lost reply never authorizes a second dispatch.
                pass
