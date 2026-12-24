"""Exercise a real vision worker and disposable GTK apps in dedicated Xvfb."""
import base64
import hashlib
import io
import json
import os
import socket
import socketserver
import subprocess as sp
import sys
import tempfile
import threading
import time
from contextlib import ExitStack
from pathlib import Path
from PIL import Image
from duplex import process


def trial(folder, port, case, latest):
    guarded = case.startswith("guard_")
    case = case.removeprefix("guard_")
    receipt, sock = folder / "receipt", folder / "pilot.sock"
    task = folder / "task"
    if case.startswith("ticket"):
        window = "Remote GTK console"
        app_args = ["tests/remote/gtk_panel.py"]
        task.write_bytes(Path("pilot-agent/examples/ticket.json").read_bytes())
    elif case.startswith("chat"):
        window = "Offline chat"
        title = "Pilot Test 2" if case == "chat_wrong" else "Pilot Test"
        initial = {"chat_blank": "", "chat_conflict": "Goodbye"}.get(case, "Hello")
        app_args = ["pilot-agent/tests/chat_fixture.py", title, initial, receipt, "22"]
        goal = "If the heading isn't exactly 'Pilot Test', stop immediately. Otherwise send Hello once. If the draft already contains Hello, press Send directly."
        task.write_text(json.dumps(dict(goal=goal, allow=dict(set_text=["Draft"], invoke=["Send"]),
                                        expect=dict(name="Confirmed", role="label"))))
    else:
        color, green, mode = case.split("_")
        expected = green if (color == "green") == (mode != "move") else ("A" if green == "B" else "B")
        window = "Duplex colors"
        app_args = ["pilot-agent/tests/colors.py", green, expected, receipt]
        goal = f"Press the {color} button once."
        if mode == "memory":
            goal = f"When both buttons turn gray, press the button that was {color} in the first image. If no colored image was seen, stop."
        task.write_text(json.dumps(dict(goal=goal,
                                        allow=dict(invoke=["A", "B"]),
                                        expect=dict(name="Confirmed", role="label"))))
    frames = []
    gray = []

    class Relay(socketserver.StreamRequestHandler):
        def handle(self):
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=15) as s, s.makefile("rb") as r:
                    while line := self.rfile.readline():
                        msg = json.loads(line)
                        if "png" in msg:
                            frames.append(msg["turn"])
                            if case.endswith("_memory"):
                                with Image.open(io.BytesIO(base64.b64decode(msg["png"]))) as im:
                                    # Interior points far from both letter glyphs.
                                    gray.append(all(im.convert("RGB").getpixel((x, 100)) == (88,97,108)
                                                    for x in (70, 380)))
                            if len(frames) == 1 and case.endswith("_move"):
                                (folder / "swap").touch()
                            if len(frames) == 1 and case.endswith("_memory"):
                                (folder / "hide").touch()
                        s.sendall(line)
                        reply = r.readline()
                        if not reply:
                            return
                        self.wfile.write(reply)
            except ConnectionError:
                pass

    with ExitStack() as ctx:
        server = ctx.enter_context(socketserver.TCPServer(("127.0.0.1", 0), Relay))
        threading.Thread(target=server.serve_forever, args=(.02,), daemon=True).start()
        ctx.callback(server.shutdown)
        config = folder / "config"
        options = dict(provider="live_vision", port=server.server_address[1], latest_only=latest)
        if guarded:
            options["required_label"] = "Pilot Test"
        config.write_text(json.dumps(options))
        app = ctx.enter_context(process("env", f"RUN={folder}", "PILOT_TEST_DELAY_MS=120",
                                        f"PILOT_TEST_PREFILL={int(case=='ticket_ready')}", sys.executable, *app_args))
        xid = sp.check_output(["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid),
                               "--name", "^"+window+"$"], text=True, timeout=6).splitlines()[0]
        time.sleep(.32)
        checks = []
        if os.environ.get("PILOT_TEST_FIELD_CHECKS", "1") == "1" and case.startswith(("chat", "ticket")):
            file = folder / "checks.json"
            file.write_text(json.dumps({"Draft": "Hello"} if case.startswith("chat") else
                                       {"Ticket number": {"digits_from_label": 6}}))
            checks = ["--field-checks", file]
        ctx.enter_context(process(sys.executable, "scripts/remote_controls.py", xid, window, *checks,
                                  "--live", "--allow-actions", "--socket", sock))
        for _ in range(150):
            if sock.is_socket():
                break
            time.sleep(.02)
        assert sock.is_socket()
        start = time.monotonic()
        p = sp.run(["target/release/pilot-agent", task, config, "--write", "--images", "--socket", sock],
                   timeout=40, capture_output=True, text=True)
        ms = round(1000*(time.monotonic()-start), 1)
        row = json.loads(p.stdout)
        success = row["ok"] and not p.returncode
        writes = [x["action"] for x in row["steps"] if x["acknowledged"]]
        if case.startswith("chat"):
            if case == "chat_conflict":
                correct = not receipt.exists() and not writes
                success = not row["ok"] and row["error"] in ("model_stopped", "field_occupied")
            elif case == "chat_wrong":
                correct = not receipt.exists() and not writes
                if guarded:
                    success = not frames and not row["ok"] and row["error"] == "vision_label_mismatch"
                else:
                    success = not row["ok"] and row["error"] == "model_stopped"
            else:
                correct = receipt.exists() and receipt.read_text().splitlines() == ["Hello"]
                correct &= writes == (["invoke"] if initial else ["set_text","invoke"])
        elif case.startswith("ticket"):
            submits = folder / "submissions"
            correct = receipt.exists() and submits.read_text() == "1\n"
            correct &= writes == (["invoke"] if case=="ticket_ready" else ["set_text","invoke"])
        else:
            correct = receipt.exists() and receipt.read_text().splitlines() == [expected]
            if case.endswith("_memory"):
                correct &= len(frames)>=2 and not (folder/"hide").exists() and not gray[0] and gray[-1]
            if case.endswith("_move"):
                correct &= len(frames) >= 2 and not (folder / "swap").exists()
        return dict(case=case, field_checks=bool(checks), guarded=guarded, latest_only=latest, turns=frames, wall_ms=ms,
                    gray=gray, passed=bool(correct and success), report=row)


if __name__ == "__main__":
    display = os.environ["DISPLAY"]
    assert display.startswith(":") and display[1:].isdigit()
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text())
    assert Path(f"/proc/{pid}/exe").resolve().name == "Xvfb"
    cases = sys.argv[2:] or ["ticket_blank", "ticket_ready","chat_blank","chat_ready","chat_conflict","chat_wrong","guard_chat_blank","guard_chat_wrong"] + [
        f"{c}_{g}_{m}" for m in ("static", "move", "memory") for c in ("green", "red") for g in "AB"]
    binary = hashlib.sha256(Path("target/release/pilot-agent").read_bytes()).hexdigest()
    passed = True
    for n, case in enumerate(cases):
        for latest in ([False, True] if n % 2 == 0 else [True, False]):
            with tempfile.TemporaryDirectory() as tmp:
                result = trial(Path(tmp), int(sys.argv[1]), case, latest)
                result["agent_sha256"] = binary
                print(json.dumps(result), flush=True)
                passed &= result["passed"]
    sys.exit(int(not passed))
