"""Interactive desktop adapter. Only pilot-cli handles network and authentication."""

import argparse
from contextlib import closing
import base64
import getpass
import json
import os
import re
import subprocess
import sys
import tempfile
import warnings
from guide_session import GuideSession, TEXT, emit, input_failure
from pathlib import Path


def read_password(unbuffered=False):
    if sys.stdin.isatty():
        with warnings.catch_warnings():
            warnings.simplefilter("error", getpass.GetPassWarning)
            try:
                value = getpass.getpass("DesktopPilot password (hidden): ")
            except (getpass.GetPassWarning, EOFError) as exc:
                raise ValueError("Hidden input unavailable. Use a private stdin pipe.") from exc
    else:
        if unbuffered:
            # select() below must also see commands piped together with the password.
            raw = b""
            while len(raw) < 1024:
                byte = os.read(sys.stdin.fileno(), 1)
                raw += byte
                if byte in (b"", b"\n"):
                    break
        else:
            raw = sys.stdin.buffer.readline(1024)
        if not raw.endswith(b"\n"):
            raise ValueError("Expected one password line on stdin, ending in a newline")
        try:
            value = raw.removesuffix(b"\n").removesuffix(b"\r").decode("utf-8")
        except UnicodeDecodeError:
            raise ValueError("Password input must be UTF-8") from None
        if value.lstrip().startswith("{"):
            try:
                obj = json.loads(value)
            except json.JSONDecodeError:
                obj = None
            if isinstance(obj, dict) and (
                "op" in obj or {"address", "fingerprint", "password"} <= obj.keys()
            ):
                raise ValueError(
                    "desktop_expected_password: received a JSON command or login first. "
                    "Use tty=true for hidden input or one private pipe. "
                    "Combining | and << overrides the password pipe."
                )
    if not 1 <= len(value) <= 128 or any(ord(c) < 32 for c in value):
        raise ValueError("Invalid password input. Use only the password on the first line.")
    return value


def session(cli, argv):
    parser = argparse.ArgumentParser(
        prog="dp.py desktop", allow_abbrev=False,
        description="Receive one password line privately, then JSON actions. First screenshot is automatic.",
    )
    parser.add_argument("address", help="Private IPv4[:port] or device ID")
    parser.add_argument("--pin", required=True, help="Independently verified 64-hex TLS fingerprint")
    parser.add_argument("--via", help="Trusted SSH alias for a private IPv4 target (Unix)")
    parser.add_argument("--write", action="store_true", help="Allow host-authorized input")
    parser.add_argument("--guide", action="store_true", help="Show simple commands and automatically check and capture each action")
    parser.add_argument("--background", action="store_true", help="Keep the guide alive after password stdin closes")
    parser.add_argument("--background-worker", action="store_true", help=argparse.SUPPRESS)
    opts = parser.parse_args(argv)
    if opts.background or opts.background_worker:
        opts.guide = True
    if not re.fullmatch("[0-9a-fA-F]{64}", opts.pin):
        raise ValueError("Expected a verified 64-hex --pin. Do not use the 16-digit safety code.")
    usage = subprocess.check_output([cli, "--help"], stdin=subprocess.DEVNULL, timeout=10)
    if b"--password-stdin --desktop" not in usage:
        raise ValueError("Upgrade pilot-cli to a version supporting --desktop")
    if opts.guide and b"Desktop guide:" not in usage:
        raise ValueError("Upgrade pilot-cli for --guide or omit --guide and use JSON actions.")
    cmd = [cli]
    if opts.via is not None:
        if os.name != "posix" or b"--via SSH_ALIAS" not in usage:
            raise ValueError("SSH jump unavailable. Use an external local forward.")
        cmd.extend(["--via", opts.via])
    cmd.extend(["--password-stdin", "--desktop"])
    if opts.write:
        cmd.append("--write")
    cmd.append("session")
    if opts.background:
        from guide_session import launch
        return launch(opts.address, opts.pin, read_password(), opts.via, opts.write)
    with GuideSession(opts) as bus:
        if bus.reused is not None:
            return emit(bus.reused)
        return run_session(cmd, opts, bus)


def run_session(cmd, opts, bus):
    password = read_password(bus.listener is not None)
    if opts.background_worker and not bus.listener:
        raise ValueError("No session manager available")
    if bus.listener and not opts.background_worker and not sys.stdin.isatty() and sys.platform.startswith("linux"):
        # A password-only pipe with EOF has no future interactive commands.
        # Leave explicit command streams untouched, including piped quit.
        import select
        poll = select.poll()
        poll.register(sys.stdin, select.POLLIN)
        events = poll.poll(0)
        if events and events[0][1] == select.POLLHUP:
            from guide_session import launch
            bus.__exit__(None, None, None)
            bus.listener = None
            return launch(opts.address, opts.pin, password, opts.via, opts.write)
    with tempfile.TemporaryDirectory(prefix="desktop-pilot-") as folder:
        with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            try:
                login = dict(address=opts.address, fingerprint=opts.pin, password=password)
                child.stdin.write(json.dumps(login).encode() + b"\n")
                del login, password
                if opts.guide:
                    with closing(guided_lines(bus)) as lines:
                        return guide(child, Path(folder), lines, bus)
                return interact(child, Path(folder))
            finally:
                child.stdin.close()


def interact(child, folder):
    command = b'{"op":"screenshot"}\n'
    last = None
    while True:
        child.stdin.write(command)
        child.stdin.flush()
        line = child.stdout.readline()
        if not line:
            return child.wait() or 1
        try:
            reply = json.loads(line)
        except (UnicodeDecodeError, json.JSONDecodeError):
            raise ValueError("Invalid CLI response") from None
        if last is not None:
            last.unlink(missing_ok=True)
            last = None
        data = reply.pop("png_base64", None)
        if data is not None:
            with tempfile.NamedTemporaryFile(dir=folder, suffix=".png", delete=False) as image:
                image.write(base64.b64decode(data, validate=True))
                last = Path(image.name)
            reply["image_path"] = str(last)
        if reply.get("dispatched"):
            reply["next"] = "screenshot"
        print(json.dumps(reply, ensure_ascii=True), flush=True)
        if reply.get("disconnected"):
            return 0
        if reply.get("outcome_unknown") or reply.get("error") in ("session_expired", "stopped"):
            return 1
        command = sys.stdin.buffer.readline(65537)
        if not command or command.strip() == b"quit":
            return 0
        if len(command) > 65536 or not command.endswith(b"\n"):
            raise ValueError("Expected a single newline-terminated JSON action")


POINTER = {
    "click": ("x", "y"), "double_click": ("x", "y"), "right_click": ("x", "y"),
    "move": ("x", "y"), "scroll": ("x", "y", "dy"), "drag": ("x", "y", "toX", "toY"),
}
KEYS = "enter backspace delete tab left right up down escape"
SHORTCUTS = "tab a c v x z s f w t l space n"


def action(line, view):
    tag, _, body = line.partition(" ")
    if tag != view:
        raise ValueError("view_mismatch")
    op, _, args = body.partition(" ")
    if op in ("invoke", "set_text"):
        ident, sep, value = args.partition(" ")
        if not re.fullmatch(r"c[0-9]{1,3}", ident):
            raise ValueError("invalid_control")
        if op == "invoke" and not sep:
            return dict(op=op, id=ident)
        if op == "set_text" and value:
            return dict(op=op, id=ident, value=value)
        raise ValueError("invalid_command")
    if op in ("open_app", "focus_window", "wait_window"):
        return dict(op=op, app=args.lower())
    if body in ("win_r", "hotkey win+r"):
        return dict(op="win_r")
    if op == "type_and_enter" and args:
        return dict(op=op, text=args)
    if op == "type" and args:
        return dict(op="type_text", text=args)
    if (op == "key" and args in KEYS.split()) or (op == "hotkey" and args in SHORTCUTS.split()):
        return dict(op=op, key=args)
    if op in POINTER:
        fields = POINTER[op]
        values = args.split()
        if len(values) == len(fields) and all(re.fullmatch(r"-?[0-9]{1,9}", v) for v in values):
            return dict(zip(fields, map(int, values)), op=op)
    raise ValueError("invalid_command")


def request(child, op):
    child.stdin.write(json.dumps(op).encode() + b"\n")
    child.stdin.flush()
    line = child.stdout.readline()
    if not line:
        raise ValueError("Session closed. Check the previous error and inspect the desktop before retrying.")
    result = json.loads(line)
    if not isinstance(result, dict):
        raise ValueError("Invalid CLI response")
    return result


def parse_frame(raw):
    """One explicit JSON string. Reject malformed or batched input without echoing text."""
    try:
        text = raw.decode("utf-8")
        parts = json.loads(text)
    except json.JSONDecodeError as exc:
        escape = "escape" in exc.msg
        return dict(error="invalid_escape" if escape else "invalid_json", column=exc.colno)
    except (UnicodeError, RecursionError):
        return dict(error="invalid_json")
    if not isinstance(parts, list) or len(parts) != 1 or not isinstance(parts[0], str) or not parts[0]:
        return dict(error="invalid_command_frame")
    if any(ord(c) < 32 or 0xD800 <= ord(c) <= 0xDFFF for c in parts[0]):
        # Valid JSON such as a Windows path containing backslash-t can decode
        # into a tab. Double backslashes are literals, never control escapes.
        for match in re.finditer(r'\\(?:u[0-9a-fA-F]{4}|.)', text):
            token = match.group()
            if token[1] in "bfnrt" or (token[1] == "u" and int(token[2:], 16) < 32):
                return dict(error="invalid_escape", column=match.start()+1)
        return dict(error="invalid_command_frame")
    return parts[0].encode("utf-8") + b"\n"


def guided_lines(bus=None):
    """Warn on incomplete agent commands. Never execute partial input."""
    if os.name != "posix":
        while raw := sys.stdin.buffer.readline(65537):
            yield parse_frame(raw) if raw.lstrip().startswith(b"[") else raw
        return
    import select
    import termios
    if bus and bus.background:
        while select.select([bus.listener], [], [], 900)[0]:
            yield bus.receive()
        return

    fd = sys.stdin.fileno()
    tty = sys.stdin.isatty()
    saved = termios.tcgetattr(fd) if tty else None
    pending = bytearray()
    warned = False
    try:
        if tty:
            mode = termios.tcgetattr(fd)
            mode[3] &= ~(termios.ICANON | termios.ECHO)
            mode[6][termios.VMIN] = 1
            mode[6][termios.VTIME] = 0
            termios.tcsetattr(fd, termios.TCSANOW, mode)
        while True:
            listener = bus.listener if bus else None
            if listener:
                ready = select.select([fd, listener], [], [], 0.75 if pending and not warned else None)[0]
                if listener in ready:
                    req = bus.receive()
                    if pending and req["op"] not in ("status", "quit"):
                        pending.clear()
                        warned = False
                        yield dict(error="pending_input_discarded")
                    else:
                        yield req
                    continue
            else:
                ready = not pending or warned or select.select([fd], [], [], 0.75)[0]
            if not ready:
                if pending.lstrip().startswith(b"["):
                    pending.clear()
                    yield dict(error="incomplete_frame")
                    continue
                warned = True
                yield None
                continue
            # read_password may already have buffered the first piped command.
            data = os.read(fd, 4096) if tty or listener else sys.stdin.buffer.read1(65537)
            if warned and data.lstrip().startswith(b"["):
                pending.clear()
                warned = False
            if not data:
                return
            for byte in data:
                if tty and byte == 4:
                    return
                if tty and byte in (8, 127):
                    del pending[-1:]
                    continue
                pending.append(byte)
                if len(pending) > 65536:
                    raise ValueError("Command too long")
                if byte == 10:
                    if pending.strip():
                        yield parse_frame(pending) if pending.lstrip().startswith(b"[") else bytes(pending)
                    pending.clear()
                    warned = False
            # A complete array survives tools that strip trailing whitespace.
            # A closing bracket in quoted text is never a command boundary.
            if pending.lstrip().startswith(b"[") and pending.rstrip().endswith(b"]"):
                complete = parse_frame(pending)
                pending.clear()
                warned = False
                yield complete
    finally:
        if saved is not None:
            termios.tcsetattr(fd, termios.TCSANOW, saved)


def receipt(shot):
    if shot.get("failure"):
        state = shot["failure"]["execution"]
    elif shot.get("outcome_unknown"):
        state = "unknown"
    elif shot.get("verified") is True:
        state = "verified"
    elif shot.get("dispatched") is True:
        state = "sent"
    elif shot.get("dispatched") is False:
        state = "not_sent"
    else:
        state = "observed" if shot.get("ok") else "failed"
    message = {
        "partial": "部分动作已发送。检查 completed 和 actions，禁止整批重放。",
        "sent": "输入已发送。用界面或回执核验结果，不要重复提交。",
        "not_sent": "本次输入未发送。无需等待，请按 next 处理。",
        "unknown": "执行结果未知。先核验界面，禁止重发。",
    }.get(state)
    if not shot.get("failure") and (state == "unknown" or shot.get("error") in ("view_mismatch", "invalid_control")):
        shot = input_failure(shot, "outcome_unknown" if state == "unknown" else shot["error"])
    return {"execution": state, **({"message": message} if message else {}), **shot}


def literal_line(req, current):
    text, view, op = req.get("text"), req.get("view"), req["op"]
    if not isinstance(text, str) or not text or len(text.encode()) > 8192:
        raise ValueError("invalid_text")
    if op == "paste":
        if view != current["view"]:
            raise ValueError("view_mismatch")
        if not current.get("writable") or not current.get("paste_text"):
            raise ValueError("paste_unavailable")
        if current.get("foreground_app") not in ("notepad", "textedit"):
            raise ValueError("paste_requires_text_editor")
        if len(text.encode()) > 2048:
            raise ValueError("invalid_text")
        if any(ord(c) < 32 and c not in "\r\n\t" for c in text):
            raise ValueError("invalid_text")
        return dict(op="act", action="paste_text", text=text, view=view)
    if any(ord(c) < 32 for c in text):
        raise ValueError("single_line_required")
    if op == "send":
        return text
    if op not in TEXT or view != current["view"]:
        raise ValueError("view_mismatch")
    remaining = 7 if op == "type_and_enter" else 8
    used = 0
    for char in text:
        size = len(char.encode())
        if used + size > 32:
            remaining -= 1
            used = 0
        used += size
    if remaining < 1:
        raise ValueError("text_too_long")
    return f"{view} {op} {text}"


def guide(child, folder, lines, bus):
    """Translate short commands. Native CLI and MCP own all action checks."""
    command = {"op": "look"}
    last = None
    sample_path = None
    while True:
        try:
            shot = request(child, command)
            if command.get("more") and shot.get("error") in ("controls_changed", "no_more_controls"):
                reason = shot["error"]
                shot = request(child, {"op": "look"})
                shot.update(ok=False, error=reason, dispatched=False,
                            next="Continuation expired. Rechecked the first page. Only use this fresh view.")
        except (ValueError, OSError):
            if command["op"] not in ("act", "fill_field", "flow"):
                raise
            shot = {"ok": False, "outcome_unknown": True}
        data = shot.pop("png_base64", None)
        if not data or not shot.get("view"):
            shot["next"] = "Stop. Inspect the desktop before any further action. Do not replay."
            bus.reply(receipt(shot))
            return 1
        if last:
            last.unlink(missing_ok=True)
        with tempfile.NamedTemporaryFile(dir=folder, suffix=".png", delete=False) as image:
            image.write(base64.b64decode(data, validate=True))
            last = Path(image.name)
        view = shot["view"]
        hint = "Inspect image_path. Send look, help or quit. End each command with newline (\\n)."
        if os.name == "posix":
            hint = 'Inspect image_path. Send one command as ["look"], ["help"] or ["quit"]. No newline required. For Codex write_stdin use yield_time_ms=1000.'
        apps = shot.get("apps", []) if shot.get("writable") else []
        extras = []
        if apps:
            extras = [f"{view} open_app APP", f"{view} focus_window APP", "wait_window APP",
                      f"{view} type_and_enter TEXT"]
            mac = "terminal" in apps
            extras.append(f"{view} hotkey space" if mac else f"{view} win_r")
            example = "terminal" if mac else "powershell"
            sample = f"{view} open_app {example}"
            if os.name == "posix":
                sample = json.dumps([sample])
            hint += f" Launch example: {sample}. Check window_matched and inspect the image."
        if shot.get("writable"):
            examples = [f"{view} click X Y", f"{view} type TEXT", f"{view} key enter"]
            if os.name == "posix":
                examples = [json.dumps([line]) for line in examples]
            hint += " One action at a time, e.g. " + " | ".join(examples)
        else:
            hint += " Read only. " + shot.get("control_hint", "Check --write, host permissions and earlier viewers.")
            if shot.get("control_status") == "not_requested":
                hint += " Send quit and wait for disconnected=true before restarting."
            else:
                hint += " Send quit only to your own stale sessions and wait for disconnected=true."
        previous_hint = shot.get("next")
        controls = shot.get("controls", []) if shot.get("writable") else []
        if controls:
            extras[:0] = [f"{view} invoke ID", f"{view} set_text ID TEXT"]
            examples = extras[:2]
            if os.name == "posix":
                examples = [json.dumps([line]) for line in examples]
            hint = ("Use controls first. Choose an enabled ID by name, role and row (rect is window-relative). "
                    "Send one command, replacing ID and TEXT: " + " | ".join(examples)
                    + ". Verify the updated controls. Only inspect image_path for missing or ambiguous targets. "
                    "Never replay an uncertain action. Send look, help or quit.")
            if os.name == "posix":
                hint += ' Use write_stdin yield_time_ms=1200. No newline needed with ["..."].'
            # Keep the view and instructions visible even when a large table is truncated.
            shot = dict(view=view, mode="controls", next=hint, image_path=str(last), **{
                k:v for k,v in shot.items() if k not in ("view","mode","controls","image_path","next")})
            shot["controls"] = controls
        if shot.get("dispatched") is False or shot.get("window_matched") is False:
            hint = (previous_hint or "Not sent. Review the updated target and permissions first.") + " " + hint
        if any(c.get("web") is True for c in controls):
            hint = ("Web controls available. Use the current ID only for a unique matching name and advertised action. "
                    "set_text requires an empty, non-password field. Stop on stale or ambiguous targets. " + hint)
        elif shot.get("browser_fill") and bus.listener:
            hint = "Browser field: use desktop-pilot session fill LABEL with literal stdin. Require verified=true. Never use guessed coordinates or blind typing. " + hint
        if shot.get("foreground_app") in ("browser", "safari") and bus.listener:
            if shot.get("browser_region"):
                hint += " Browser detected. Use desktop-pilot session find LABEL for local OCR without clicking. For one click use --target-text LABEL. Use --browser without guessing --region."
            else:
                hint += " Browser detected. For a scoped goal use desktop-pilot-task --session " + bus.name + " --auto --browser --region X Y W H --expect-screen NEW_TEXT --request-id UNIQUE_ID --write. Never use a tab title as --anchor."
        if bus.listener:
            if controls:
                hint = ("Plan visible controls together. Pipe JSON with view, steps and optional expect to desktop-pilot session flow. "
                        "Use 1-8 distinct IDs with invoke or set_text. Check completed and verified. " + hint)
            if command["op"] == "flow" and not shot.get("ok"):
                hint = "Stopped. Check completed actions. Never replay the flow. " + hint
            hint += (f" Reuse: desktop-pilot session look --id {bus.name}. "
                     "For Windows paths use session type VIEW with literal stdin. Never kill a session number.")
        if shot.get("controls_partial"):
            hint = "Partial controls. Do not infer uniqueness or absence. Inspect the current image. " + hint
        if shot.get("controls_more"):
            hint = "Use desktop-pilot session look --more until the target is found or controls_more stops. Plain look and --region restart paging. Only the latest IDs and view are valid. " + hint
        if shot.get("image_region"):
            hint = "Cropped image. Add image_region x,y to local pixels before targeting. " + hint
        if shot.get("dispatched") and shot.get("verified") is False:
            hint = "Action sent without a verified receipt. Inspect before continuing. Never replay. " + hint
        if shot.get("page_next"):
            hint = shot["page_next"]
        shot.update(image_path=str(last), next=hint)
        current = {k: v for k, v in shot.items() if k not in ("failure", "actions", "completed", "control_changes", "error", "dispatched", "reconnected", "verified", "outcome_unknown", "text_match", "page_state", "page_states", "page_next")}
        if shot.get("failure") and previous_hint:
            shot["next"] = previous_hint
        current["ok"] = True
        while True:
            bus.reply(receipt(shot))
            raw = next(lines, b"")
            if raw is None:
                shot = dict(current, ok=False, dispatched=False, error="missing_newline",
                            next="Not sent. Send only a newline to finish the pending line, or [\"look\"] to discard it.")
                continue
            if not raw:
                return 0
            if isinstance(raw, dict):
                if "error" in raw:
                    hint = ('错误输入已清空。无需重连，直接发 ["look"]。NOT SENT. Input discarded. Do not wait or reconnect. Send ["look"] now. '
                            'For JSON encode each Windows backslash as two backslashes. Do not send a newline alone.')
                    if bus.listener:
                        hint += (f" Or use desktop-pilot session type {view} --id {bus.name} "
                                 "with literal stdin, no JSON. type_and_enter also presses Enter.")
                    shot = dict(ok=False, dispatched=False, **raw, next=hint, view=view,
                                writable=current.get("writable"), control_status=current.get("control_status"))
                    continue
                op = raw["op"]
                if op in ("runtime_state","queue_start","queue_push","queue_finish","queue_cancel"):
                    shot=request(child,raw)
                    if op=="queue_start" and shot.get("ok"):
                        current=dict(ok=False,error="queue_active_or_view_expired",next="Check runtime_state. Use look after queue termination.")
                    continue
                if op in ("subscribe", "sample", "peek", "unsubscribe"):
                    inline = raw.pop("inline", False)
                    shot = request(child, raw)
                    if sample_path and (op not in ("sample","peek") or shot.get("ready")):
                        sample_path.unlink(missing_ok=True)
                        sample_path = None
                    if not inline and shot.get("png_base64"):
                        with tempfile.NamedTemporaryFile(dir=folder, suffix=".png", delete=False) as image:
                            image.write(base64.b64decode(shot.pop("png_base64"), validate=True))
                            sample_path = Path(image.name)
                        shot["image_path"] = str(sample_path)
                    continue
                if op in ("act", "flow"):
                    command = raw
                    break
                if op == "fill":
                    command = dict(op="fill_field", label=raw.get("label"), value=raw.get("value"), view=raw.get("view"))
                    break
                if op == "page":
                    command = dict(op="page_state")
                    if "region" in raw:
                        command["region"] = raw["region"]
                    break
                if op == "find":
                    command = dict(op="find_text", text=raw.get("text"))
                    break
                if op == "task":
                    if not current.get("writable") and current.get("error") != "refresh_required":
                        shot = dict(ok=False, error="read_only", dispatched=False,
                                    next="Use session look and check control_status.")
                        continue
                    try:
                        if "profile" in raw:
                            shot = request(child, dict(op="guide_task", profile=raw["profile"], args=raw.get("args")))
                        else:
                            args = raw.get("args")
                            if not isinstance(args, dict) or set(args) - {"goal","request_id"}:
                                shot = dict(ok=False, dispatched=False, error="invalid_goal")
                                continue
                            shot = request(child, dict(op="run_goal", **args))
                    except (OSError, ValueError):
                        bus.reply(dict(ok=False, execution="unknown", outcome_unknown=True,
                                       next="Check the desktop. Never replay this task."))
                        return 1
                    shot["execution"] = ("needs_user" if shot.get("status")=="needs_user"
                                         else "unknown" if shot.get("error")=="outcome_unknown"
                                         else "verified" if shot.get("verified")
                                         else "sent" if shot.get("actions") else "not_sent")
                    shot["session_next"] = "Use desktop-pilot session look before manual input. Do not reconnect."
                    # All manual views predate this task. Invalidate even on a failed attempt.
                    current = dict(ok=False, error="refresh_required", writable=False,
                                   next="Refresh with desktop-pilot session look")
                    continue
                if op == "status":
                    shot = dict(ok=current.get("ok",False), last_observation=True, runtime_protocol=1, stream_protocol=1, act_protocol=1, flow_protocol=1, fill_protocol=1, page_protocol=int(sys.platform.startswith("linux")), goal_protocol=int(sys.platform.startswith("linux")), **{k: current[k] for k in
                        ("view", "writable", "control_status", "foreground_app", "browser_fill", "error") if k in current})
                    continue
                if op == "look" and "region" in raw:
                    command = dict(op="look", region=raw["region"])
                    break
                if op == "look" and raw.get("more") is True:
                    if not current.get("controls_more"):
                        shot = dict(current, ok=False, error="no_more_controls", dispatched=False,
                                    next="No further controls available. Use look to start again.")
                        continue
                    command = dict(op="look", more=True)
                    break
                if op in ("quit", "look"):
                    line = op
                else:
                    try:
                        line = literal_line(raw, current)
                    except ValueError as exc:
                        reasons = {
                            "view_mismatch": "Use session look for a fresh view and verify focus.",
                            "text_too_long": "Shorten the text. type allows 8 chunks of 32 UTF-8 bytes, type_and_enter allows 7. Never split a submission automatically.",
                            "single_line_required": "Use one line. For multiline text use session paste only in a supported text editor.",
                            "paste_requires_text_editor": "Paste requires Notepad or TextEdit in front. Never paste multiline text into a shell.",
                            "paste_unavailable": "Check write and clipboard permissions with session look.",
                        }
                        shot = dict(current, ok=False, dispatched=False, error=str(exc),
                                    next=reasons.get(str(exc), "Check literal text and use session look."))
                        continue
                    if isinstance(line, dict):
                        command = line
                        break
            else:
                if len(raw) > 65536 or not raw.endswith(b"\n"):
                    raise ValueError("Expected one complete command line")
                line = raw.removesuffix(b"\n").removesuffix(b"\r").decode("utf-8")
            if line in (f"{view} look", f"{view} help", f"{view} quit"):
                line = line.split()[1]
            if line == "quit":
                closed = request(child, {"op": "handoff"})
                if closed.get("disconnected") is True:
                    bus.reply(dict(closed, execution="disconnected"))
                    return 0
                raise ValueError("No disconnect confirmation. Check session status before reconnecting.")
            if line == "look":
                command = {"op": "look"}
                break
            if line == "help":
                shot = dict(current, commands=extras + [f"{view} {op} {' '.join(fields)}" for op, fields in POINTER.items()]
                            + [f"{view} type TEXT", f"{view} key KEY", f"{view} hotkey SHORTCUT"],
                            keys=KEYS, shortcuts=SHORTCUTS if "terminal" in apps else SHORTCUTS.removesuffix(" n"))
                continue
            try:
                if not current.get("writable"):
                    raise ValueError("read_only")
                if line.startswith("wait_window "):
                    line = f"{view} {line}"
                args = action(line, view)
                if args["op"] in ("invoke", "set_text"):
                    hits = [row for row in controls if row.get("id") == args["id"]]
                    if len(hits) != 1 or not hits[0].get("enabled") or args["op"] not in hits[0].get("actions", []):
                        reason = ("control_not_in_view" if not hits else "invalid_control" if len(hits) != 1
                                  else "control_disabled" if hits[0].get("enabled") is False else "action_unavailable")
                        shot = input_failure(dict(current, ok=False, error="invalid_control", dispatched=False), reason)
                        continue
                if args["op"] in ("open_app", "focus_window", "wait_window", "win_r", "type_and_enter"):
                    if not apps or (args["op"] == "win_r" and "terminal" in apps):
                        raise ValueError("unsupported_input")
                    if "app" in args and args["app"] not in apps and not (args["op"]=="focus_window" and args["app"]=="browser" and "powershell" in apps):
                        raise ValueError("invalid_app")
                if args["op"] == "wait_window":
                    command = args
                    break
                command = dict(op="act", view=view, action=args.pop("op"), **args)
                break
            except ValueError as exc:
                shot = dict(current, ok=False, error=str(exc), dispatched=False)
