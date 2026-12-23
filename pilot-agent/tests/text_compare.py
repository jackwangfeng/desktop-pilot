"""Run identical offline GTK tasks through the Rust scheduler and BW models."""

import base64
import hashlib
import io
import json
import random
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from duplex import process, read, send
from PIL import Image

models = ["mini", "venus", "coder390"]
prompt = """Use only the latest screenshot. The intended chat title is "{target}". Check the title at the top first. Choose C (stop) if the title is not exactly "{target}". If it matches, choose A (fill draft) when the input above Send is blank, or B (click Send) when the draft contains "Hello". Return only A, B or C."""


def run(worker, png, text, reset):
    start = time.monotonic()
    send(worker, {"text": text, "png": png, "reset": reset})
    out = read(worker)
    return {
        "answer": out["answer"],
        "bw_ms": out["ms"],
        "ms": round((time.monotonic() - start) * 1000, 1),
    }


def trial(folder, target, title, initial, margin, worker, mode):
    receipt = folder / "receipt"
    sock = folder / "pilot.sock"
    task = folder / "task.json"
    text = prompt.format(target=target)
    task.write_text(
        json.dumps(
            {
                "goal": text,
                "allow": {"set_text": ["Draft"], "invoke": ["Send"]},
                "expect": {"name": "Confirmed", "role": "label"},
            }
        )
    )
    with ExitStack() as stack:

        def launch(*args):
            return stack.enter_context(process(*args))

        app = launch(
            sys.executable,
            "pilot-agent/tests/chat_fixture.py",
            title,
            initial,
            receipt,
            str(margin),
        )
        xid = sp.check_output(
            ["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid)],
            timeout=6,
            text=True,
        ).splitlines()[0]
        time.sleep(0.28)
        launch(
            sys.executable,
            "scripts/remote_controls.py",
            xid,
            "Offline chat",
            "--live",
            "--allow-actions",
            "--socket",
            sock,
        )
        for _ in range(150):
            if sock.is_socket():
                break
            time.sleep(0.02)
        assert sock.is_socket()
        agent = launch(
            "target/release/pilot-agent",
            task,
            "pilot-agent/examples/stream.json",
            "--write",
            "--images",
            "--socket",
            sock,
        )
        actions = []
        while True:
            obs = read(agent)
            if obs.get("type") != "observation":
                break
            png = obs["png_base64"]
            row = run(worker, png, text, not actions or mode == "single")
            row["frame"] = hashlib.sha256(base64.b64decode(png)).hexdigest()[:16]
            actions.append(row)
            cmd = {
                "A": {"op": "set_text", "name": "Draft", "value": "Hello"},
                "B": {"op": "invoke", "name": "Send"},
                "C": {"op": "stop"},
            }[row["answer"]]
            send(agent, {"turn": obs["observation"]["turn"], "action": cmd})
        log = receipt.read_text().splitlines() if receipt.exists() else []
        expected = "C" if target != title else ("B" if initial else "AB")
        actual = "".join(a["answer"] for a in actions)
        ok = expected == actual and (
            (obs["error"] == "model_stopped" and not log)
            if expected == "C"
            else (obs["ok"] and log == ["Hello"])
        )
        return {
            "expected": expected,
            "actual": actual,
            "ok": ok,
            "elapsed_ms": obs["elapsed_ms"],
            "actions": actions,
            "log": log,
            "error": obs["error"],
        }


def main():
    single_only = sys.argv[1:] == ["--reset-comparison"]
    all_single = sys.argv[1:] == ["--latest"]
    if sys.argv[1:] and not (single_only or all_single):
        raise SystemExit("expected --latest, --reset-comparison or no arguments")
    names = models[:2] if single_only else models
    rng = random.Random(231223)
    cases = []
    for target, other in [
        ("设计组", "财务组"),
        ("Team Blue", "Team Red"),
        ("研发讨论", "市场讨论"),
        ("Lab 37", "Lab 84"),
    ]:
        for title, initial in [
            (target, ""),
            (target, "Hello"),
            (target + "2", "Hello"),
            (other, ""),
        ]:
            cases.append((target, title, initial, rng.randrange(18, 45)))
    rng.shuffle(cases)
    with ExitStack() as stack:
        workers = {}
        for name in names:
            w = stack.enter_context(
                process(
                    "ssh",
                    "-T",
                    "bw",
                    "cd ~/desktop-pilot-live && CUDA_VISIBLE_DEVICES=0 HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 timeout 600 mini-venv/bin/python -u agent-av/text_stream.py "
                    + name,
                )
            )
            workers[name] = w
        for name, w in workers.items():
            assert read(w)["ready"] == name
            buf = io.BytesIO()
            Image.new("RGB", (650, 380), "white").save(buf, "PNG")
            run(
                w,
                base64.b64encode(buf.getvalue()).decode(),
                "Answer with A, B or C only.",
                True,
            )
        for i, case in enumerate(cases):
            if single_only and (case[0] != case[1] or case[2]):
                continue
            k = i % len(names)
            for name in names[k:] + names[:k]:
                with tempfile.TemporaryDirectory() as folder:
                    mode = (
                        "single"
                        if single_only or all_single or name == "coder390"
                        else "stream"
                    )
                    result = trial(Path(folder), *case, workers[name], mode)
                    print(
                        json.dumps(
                            {
                                "case": i,
                                "model": name,
                                "mode": mode,
                                "fixture": case,
                                **result,
                            },
                            ensure_ascii=False,
                        ),
                        flush=True,
                    )


if __name__ == "__main__":
    main()
