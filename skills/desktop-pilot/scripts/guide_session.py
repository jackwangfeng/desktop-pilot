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
import subprocess
import time

TEXT = ("type", "type_and_enter", "paste")
RUNTIME = ("runtime_state","queue_start","queue_push","queue_finish","queue_cancel")
STREAMS = ("subscribe", "peek", "sample", "unsubscribe")
COMMANDS = (*RUNTIME, "drive", *STREAMS, "act", "flow", "look", "page", "find", "fill", "status", "quit", "send", *TEXT)


def session_scope():
    # Retain existing Codex socket paths. Other hosts must supply a trusted,
    # conversation-specific identifier, never a global or workspace default.
    thread = os.environ.get("CODEX_THREAD_ID")
    if thread:
        return thread
    external = os.environ.get("DESKTOP_PILOT_SESSION_ID", "")
    if re.fullmatch(r"[A-Za-z0-9._:-]{16,128}", external):
        return "host\0" + external
    return None


def directory():
    thread = session_scope()
    if os.name != "posix" or not thread:
        return None
    scope = hashlib.sha256(thread.encode()).hexdigest()[:24]
    root = Path(f"/tmp/dp-guide-{os.getuid()}-{scope}")
    root.mkdir(mode=0o700, exist_ok=True)
    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Unsafe guide session directory")
    return root


def input_failure(reply, reason):
    """Local guide rejections never reached the native action worker."""
    unknown = reason == "outcome_unknown"
    state = "unknown" if unknown else "not_sent"
    hint = {
        "control_disabled": "控件已禁用。检查前置条件或其他可用控件，不要改用坐标点击。",
        "action_unavailable": "该控件不支持所请求的动作，检查 enabled 和 actions。",
        "control_not_in_view": "当前控件表没有这个 ID，检查 controls_more 和最新控件表。",
        "view_mismatch": "旧 view 已失效，丢弃旧 ID 和坐标。",
        "outcome_unknown": "无法确认动作是否送达，核实实际结果，禁止重发。",
    }.get(reason, "检查控件 ID 和当前可用动作。")
    source = "returned_view" if reply.get("view") else "look"
    next_hint = "检查本次返回的 view。" if source == "returned_view" else "请先用 desktop-pilot session look 核实界面。"
    return {**reply, "execution": state, "next": hint + next_hint,
            "failure": dict(reason=reason, execution=state, retryable=False, inspect=source, hint=hint)}


def emit(reply):
    print(json.dumps(reply, ensure_ascii=False, separators=(",", ":")), flush=True)
    return 0 if reply.get("ok") else 1


def query(path, request):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout({"status": 2, "task": 190, "flow": 60}.get(request["op"], 25))
        try:
            client.connect(str(path))
        except (FileNotFoundError, ConnectionRefusedError):
            return dict(ok=False, error="session_closed", dispatched=False)
        try:
            client.sendall(json.dumps(request, ensure_ascii=False).encode() + b"\n")
            with client.makefile("rb") as stream:
                return json.loads(stream.readline((64 if request["op"] in ("sample","peek") else 8) << 20))
        except (OSError, ValueError):
            if request["op"] in (*STREAMS, "runtime_state", "status", "look", "page", "find"):
                return dict(ok=False, dp_session=path.stem, error="session_unavailable",
                            next="Check the original guide. Do not start a duplicate connection.")
            return input_failure(dict(ok=False, outcome_unknown=True, error="outcome_unknown"), "outcome_unknown")


def launch(address, pin, password, via, write):
    if not directory():
        raise ValueError("Background sessions require a POSIX host session (DESKTOP_PILOT_SESSION_ID or CODEX_THREAD_ID)")
    cmd = [sys.executable, str(Path(__file__).with_name("dp.py")), "desktop",
           address, "--pin", pin, "--guide", "--background-worker"]
    if via:
        cmd.extend(["--via", via])
    if write:
        cmd.append("--write")
    if not isinstance(password, str) or not password or any(ord(c)<32 for c in password):
        raise ValueError("Invalid login line")
    import select
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        proc.stdin.write(password.encode()+b"\n")
        proc.stdin.close()
        if not select.select([proc.stdout], [], [], 40)[0]:
            raise ValueError("Background startup timeout")
        line = proc.stdout.readline(8 << 20)
        if not line:
            raise ValueError("Background session did not open. Check host, certificate and login file.")
        return emit(json.loads(line))
    except BaseException:
        if proc.poll() is None:
            proc.terminate()
        proc.wait()
        raise
    finally:
        proc.stdout.close()


def login_info(path):
    from mcp_stdio import private_line
    data = json.loads(private_line(path))
    if not isinstance(data, dict) or set(data) != {"address", "fingerprint", "password"} or not all(
            isinstance(v,str) and v for v in data.values()):
        raise ValueError("Expected an authorized whole-desktop login file")
    return data


def session_name(address, pin, via, write):
    scope = json.dumps([address, pin.lower(), via, write])
    return "dp-" + hashlib.sha256(scope.encode()).hexdigest()[:16]


def attached_task(session, login_file, via, profile, goal, request_id=None):
    root = directory()
    if not root:
        if session:
            raise ValueError("Missing host session scope")
        return None
    if session:
        if session == "auto":
            paths = list(root.glob("dp-*.sock"))
            if len(paths) != 1:
                raise ValueError("Select --session dp-... from desktop-pilot session list")
            path = paths[0]
        elif re.fullmatch(r"dp-[0-9a-f]{16}", session):
            path = root / (session + ".sock")
        else:
            raise ValueError("Use a dp- ID or auto")
    else:
        if not any(root.glob("dp-*.sock")):
            return None
        login = login_info(login_file)
        name = session_name(login["address"], login["fingerprint"], via, True)
        path = root / (name + ".sock")
        if not path.exists():
            return None
    status = query(path, dict(op="status"))
    if not status.get("ok") and status.get("error") != "refresh_required":
        return emit(dict(ok=False, error=status.get("error","session_unavailable"), dispatched=False,
                         next="Check desktop-pilot session list and look. No new login attempted."))
    if "background" not in status:
        return emit(dict(ok=False, error="guide_upgrade_required", dispatched=False,
                         next="Close your own previous guide with session quit, then use session start."))
    if profile is None:
        if status.get("goal_protocol") != 1:
            return emit(dict(ok=False, error="guide_upgrade_required", dispatched=False,
                             next="Restart only this guide with session quit and session start --write. No goal sent."))
        args = dict(goal=goal)
        if request_id:
            args["request_id"] = request_id
        report = query(path, dict(op="task", args=args))
        report.update(reused=True, dp_session=path.stem)
        emit(report)
        return 0 if report.get("verified") else 1
    if not os.path.isabs(profile):
        raise ValueError("Use an absolute private desktop profile")
    fd = os.open(profile, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(fd)
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                or info.st_mode & 0o077 or info.st_nlink != 1 or info.st_size > 65536):
            raise ValueError("Use an owned private desktop profile, 65536 bytes maximum")
        config = json.loads(source.read(65537))
    report = query(path, dict(op="task", profile=config, args=dict(goal=goal)))
    report.update(reused=True, dp_session=path.stem)
    emit(report)
    return 0 if report.get("ok") and report.get("verified") else 1


def manage(argv):
    if argv[:1] == ["goal"]:
        parser = argparse.ArgumentParser(prog="desktop-pilot session goal", allow_abbrev=False,
            description="Pass one authorized goal on stdin. No coordinates or profile. Requires a writable Linux guide.")
        parser.add_argument("--id", default="auto")
        parser.add_argument("--request-id")
        args = parser.parse_args(argv[1:])
        if sys.stdin.isatty():
            parser.error("Pass the goal on stdin")
        goal = sys.stdin.read(4097).rstrip("\r\n")
        if not goal.strip() or len(goal.encode()) > 4096 or "\n" in goal or "\r" in goal:
            parser.error("Provide one nonempty goal, up to 4096 UTF-8 bytes")
        return attached_task(args.id, None, None, None, goal, args.request_id)
    if argv[:1] == ["start"]:
        parser = argparse.ArgumentParser(prog="desktop-pilot session start", allow_abbrev=False)
        parser.add_argument("--login-file", required=True)
        parser.add_argument("--via")
        parser.add_argument("--write", action="store_true")
        args = parser.parse_args(argv[1:])
        login = login_info(args.login_file)
        return launch(login["address"], login["fingerprint"], login["password"], args.via, args.write)
    parser = argparse.ArgumentParser(prog="desktop-pilot session", allow_abbrev=False,
        description="Reuse this host session's open guide. Use flow with a JSON view and steps on stdin, or send one command.")
    parser.add_argument("op", choices=("list", *COMMANDS))
    parser.add_argument("view", nargs="?", help="Required for type, type_and_enter and paste")
    parser.add_argument("--id", help="DP session string from list, never a PID or tool session number")
    parser.add_argument("--more", action="store_true", help="Read the next page of web controls with look")
    parser.add_argument("--streams", help="Comma-separated video or keyframes, controls, events, ocr, state")
    parser.add_argument("--max-fps", type=int, choices=range(1,16))
    parser.add_argument("--reset", action="store_true", help="Request a new full sample")
    parser.add_argument("--count", type=int, help="Number of samples to emit as JSON lines, up to 1000")
    parser.add_argument("--region", nargs=4, type=int, metavar=("X","Y","W","H"), help="Desktop pixels for look detail or verified browser pixels for page")
    args = parser.parse_args(argv)
    if args.more and args.op != "look":
        parser.error("--more requires look")
    if (args.streams is not None or args.max_fps is not None) and args.op != "subscribe":
        parser.error("--streams and --max-fps require subscribe")
    if (args.reset and args.op != "sample") or (args.count is not None and args.op not in ("sample","peek")):
        parser.error("--reset requires sample and --count requires sample or peek")
    if args.region and (args.op not in ("page", "look") or args.more):
        parser.error("--region requires page or look without --more")
    root = directory()
    if not root:
        raise ValueError("Requires a POSIX host session (DESKTOP_PILOT_SESSION_ID or CODEX_THREAD_ID). Otherwise use the original guide stdin.")
    if (args.op in TEXT or args.op in ("find", "fill")) != bool(args.view):
        parser.error("Use find LABEL, fill LABEL with literal stdin, or supply VIEW for type, type_and_enter or paste")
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
    if args.more:
        req["more"] = True
    if args.op in (*RUNTIME,"drive"):
        if query(paths[0], {"op":"status"}).get("runtime_protocol") != 1:
            return emit(dict(ok=False, error="session_upgrade_required"))
        if args.op == "drive":
            from runtime_drive import drive
            return drive(lambda req: query(paths[0],req),emit)
        if args.op != "runtime_state":
            if sys.stdin.isatty():
                parser.error("Pipe one JSON object on stdin")
            raw=sys.stdin.buffer.read(32769)
            try:
                fields=json.loads(raw) if len(raw)<=32768 else None
            except (ValueError,RecursionError):
                fields=None
            if not isinstance(fields,dict) or "op" in fields:
                parser.error("Provide a JSON object without op, at most 32768 bytes")
            req.update(fields)
        return emit(query(paths[0], req))
    if args.op in STREAMS:
        if query(paths[0], {"op":"status"}).get("stream_protocol") != 1:
            return emit(dict(ok=False, error="session_upgrade_required"))
        if args.op == "subscribe":
            if not args.streams:
                parser.error("Use --streams controls,events,state or another combination")
            req.update(streams=args.streams.split(","), max_fps=args.max_fps or 2)
        if args.op in ("sample","peek"):
            if args.count is not None and not 1 <= args.count <= 1000:
                parser.error("--count must be 1 to 1000")
            req.update(inline=args.count is not None)
            if args.op=="sample":
                req["reset"]=args.reset
            remaining = args.count or 1
            while remaining:
                reply = query(paths[0], req)
                if not reply.get("ok"):
                    return emit(reply)
                if reply.get("ready") is False:
                    time.sleep(min(1, max(0.01, reply.get("retry_ms", 50)/1000)))
                    continue
                emit(reply)
                req.pop("reset",None)
                remaining -= 1
            return 0
    if args.region:
        req["region"] = args.region
    if args.op == "page" and query(paths[0], {"op": "status"}).get("page_protocol") != 1:
        return emit(dict(ok=False, dispatched=False, error="session_upgrade_required",
                         next="Use a current Linux guide for page observations."))
    if args.op == "act":
        if sys.stdin.isatty():
            parser.error("Pipe JSON with view and action on stdin")
        try:
            data = sys.stdin.buffer.read(32769)
            action = json.loads(data) if len(data) <= 32768 else None
        except (ValueError, RecursionError):
            action = None
        if (not isinstance(action, dict) or "op" in action or "frame" in action
                or not isinstance(action.get("view"), str) or not isinstance(action.get("action"), str)):
            parser.error("Expected view, action and optional expect")
        status = query(paths[0], {"op":"status"})
        if status.get("act_protocol") != 1:
            return emit(dict(ok=False, error="session_upgrade_required", dispatched=False))
        if status.get("view") != action["view"]:
            return emit(input_failure(dict(ok=False, error="view_mismatch", dispatched=False), "view_mismatch"))
        req.update(action)
    if args.op == "flow":
        if sys.stdin.isatty():
            parser.error("Pipe JSON with view and steps on stdin")
        try:
            data = sys.stdin.buffer.read(32769)
            plan = json.loads(data) if len(data) <= 32768 else None
        except (ValueError, RecursionError):
            plan = None
        if (not isinstance(plan, dict) or set(plan) - {"view","steps","expect"}
                or not isinstance(plan.get("view"), str) or not isinstance(plan.get("steps"), list)):
            parser.error("Expected view, steps and optional expect")
        status = query(paths[0], {"op":"status"})
        if status.get("flow_protocol") != 1:
            return emit(dict(ok=False, error="session_upgrade_required", dispatched=False))
        if status.get("view") != plan["view"]:
            return emit(input_failure(dict(ok=False, error="view_mismatch", dispatched=False), "view_mismatch"))
        req.update(plan)
    if args.op == "find":
        req["text"] = args.view
    if args.op == "fill":
        status = query(paths[0], {"op": "status"})
        if status.get("fill_protocol") != 1:
            return emit(dict(ok=False, dispatched=False, error="session_upgrade_required",
                             next="Old or unavailable guide. Check session list and restart this guide before filling."))
        if not status.get("view") or not status.get("writable") or not status.get("browser_fill"):
            return emit(dict(ok=False, dispatched=False, error="browser_fill_unavailable",
                             next="Run session look. Requires a writable foreground Windows browser on build 99 or later."))
        if sys.stdin.isatty():
            parser.error("Pipe a single literal field value on stdin")
        value = sys.stdin.buffer.read(1027).decode("utf-8").removesuffix("\n").removesuffix("\r")
        if not value.strip() or len(value)>256 or any(ord(c)<32 or 127<=ord(c)<=159 for c in value):
            parser.error("Supply 1 to 256 printable characters on one line")
        req.update(label=args.view, value=value, view=status["view"])
    if args.op in TEXT or args.op == "send":
        if sys.stdin.isatty():
            parser.error("Pipe literal text or use a quoted heredoc")
        value = sys.stdin.buffer.read(8193)
        if len(value) > 8192:
            parser.error("Input exceeds 8192 bytes")
        # Normalize before IPC so a running guide can keep its current view.
        # Literal text entry is deliberately never decoded as a command.
        if args.op == "send" and value.lstrip().startswith(b"["):
            from desktop_session import parse_frame
            frame = parse_frame(value)
            if isinstance(frame, dict):
                return emit(dict(ok=False, dispatched=False, execution="not_sent", **frame,
                                 next='未发送。session send 只接受一条纯文本命令或单字符串 JSON 数组，如 V click X Y 或 ["V click X Y"]。用 session look 核对最新 view，无需重连。'))
            value = frame
        req.update(text=value.decode("utf-8").removesuffix("\n").removesuffix("\r"), view=args.view)
    return emit(query(paths[0], req))


class GuideSession:
    def __init__(self, opts):
        self.address = opts.address
        self.background = opts.background_worker
        self.listener = self.client = self.reused = self.path = None
        self.root = directory() if opts.guide else None
        if self.root:
            self.name = session_name(opts.address, opts.pin, opts.via, opts.write)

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
                req = json.loads(stream.readline(131073))
            if isinstance(req, dict) and req.get("op") in (*COMMANDS, "task"):
                return req
        except (OSError, ValueError):
            pass
        return {"op": "invalid"}

    def reply(self, shot):
        if self.listener:
            shot = dict(dp_session=self.name, address=self.address, background=self.background, **shot)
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
