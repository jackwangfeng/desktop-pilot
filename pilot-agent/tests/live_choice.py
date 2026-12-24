"""Run only in a dedicated Xvfb. All writes go to local disposable GTK windows."""
import json
import os
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from duplex import process
from text_compare import prompt
from vision.live_choice import operate


def trial(worker, folder, case, keep):
    receipt, sock = folder / "receipt", folder / "pilot.sock"
    target = "Pilot Test"
    swap = None
    if case.startswith("chat"):
        title = target + (" 2" if case == "chat_wrong" else "")
        initial = "" if case == "chat_empty" else "Hello"
        app_args = ["pilot-agent/tests/chat_fixture.py", title, initial, receipt, "22"]
        window = "Offline chat"
        question = prompt.format(target=target)
        choices = {"A": dict(op="set_text", name="Draft", value="Hello"),
                   "B": dict(op="invoke", name="Send")}
        allow = dict(set_text=["Draft"], invoke=["Send"])
        expected = "C" if title != target else "B" if initial else "AB"
        log = [] if expected == "C" else ["Hello"]
    else:
        color, initial, mode = case.split("_")
        expected = initial if color == "green" else ("A" if initial == "B" else "B")
        if mode == "move":
            expected = "A" if expected == "B" else "B"
            swap = (folder / "swap").touch
        window = "Duplex colors"
        app_args = ["pilot-agent/tests/colors.py", initial, expected, receipt]
        question = f"On the LAST desktop image only, what letter is on the {color} button? A, B, or C if absent."
        allow = dict(invoke=["A", "B"])
        choices = {k: dict(op="invoke", name=k) for k in "AB"}
        log = [expected]
    task = folder / "task"
    task.write_text(json.dumps(dict(goal=question, allow=allow,
                                    expect=dict(name="Confirmed", role="label"))))
    with ExitStack() as ctx:
        app = ctx.enter_context(process(sys.executable, *app_args))
        xid = sp.check_output(["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid),
                               "--name", "^"+window+"$"], text=True, timeout=6).splitlines()[0]
        time.sleep(0.32)
        ctx.enter_context(process(sys.executable, "scripts/remote_controls.py", xid, window,
                                  "--live", "--allow-actions", "--socket", sock))
        for _ in range(150):
            if sock.is_socket():
                break
            time.sleep(.02)
        assert sock.is_socket()
        agent = ctx.enter_context(process("target/release/pilot-agent", task,
                                          "pilot-agent/examples/stream.json", "--write",
                                          "--images", "--socket", sock))
        row = operate(agent, worker, question, choices, keep=keep, on_first=swap)
        got = "".join(r["choice"] for r in row["decisions"] if not r["discarded"])
        actual = receipt.read_text().splitlines() if receipt.exists() else []
        passed = actual == log and got == expected and (row["ok"] if log else row["error"] == "model_stopped")
        return dict(case=case, keep=keep, expected=expected, got=got, receipt=actual,
                    passed=passed and (not swap or row["stale"] > 0), **row)


if __name__ == "__main__":
    display = os.environ["DISPLAY"]
    assert display.startswith(":") and display[1:].isdigit()
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text())
    assert Path(f"/proc/{pid}/exe").resolve().name == "Xvfb"
    model = sys.argv[1]
    if model not in ("mini", "joy", "decisions"):
        raise SystemExit("Specify mini, joy or decisions")
    cases = [f"{color}_{letter}_{mode}" for mode in ["static","move"]
             for color in ["green","red"] for letter in "AB"] + ["chat_empty", "chat_ready", "chat_wrong"]
    if model == "decisions":
        if not __debug__ or sys.argv[2:] != ["--synthetic-only"]:
            raise SystemExit("Requires Xvfb checks and --synthetic-only")
        with process(sys.executable, "-B", "-m", "vision.decisions_choice") as worker:
            passed = True
            for case in cases:
                with tempfile.TemporaryDirectory() as tmp:
                    row = trial(worker, Path(tmp), case, False)
                    print(json.dumps(row), flush=True)
                    passed &= row["passed"]
            sys.exit(int(not passed))
    with process("ssh", "-T", "-oBatchMode=yes", "bw",
                 f"nc -N -U ~/desktop-pilot-live/{model}.sock") as worker:
        for n, case in enumerate(cases):
            for keep in ([True,False] if n % 2 == 0 else [False,True]):
                with tempfile.TemporaryDirectory() as tmp:
                    print(json.dumps(trial(worker, Path(tmp), case, keep)), flush=True)
