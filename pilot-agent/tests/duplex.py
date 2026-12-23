"""Stream synthetic speech and real GTK frames, never touch a personal desktop."""

import base64
import io
import json
import re
import subprocess as sp
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from PIL import Image, ImageChops

PROMPT = (
    "Streaming Omni Conversation. You control a desktop. Listen to the user's question, "
    "look at the two colored buttons and answer with just one letter A or B. No explanation."
)


@contextmanager
def process(*args):
    with sp.Popen(args, stdin=sp.PIPE, stdout=sp.PIPE, text=True) as p:
        try:
            yield p
        finally:
            if p.poll() is None:
                p.terminate()


def read(p):
    line = p.stdout.readline()
    if not line:
        raise RuntimeError("process exited before reply")
    return json.loads(line)


def send(p, msg):
    print(json.dumps(msg), file=p.stdin, flush=True)


def test(worker, green, color, folder, swap, refresh, flush):
    expected = green if color == "green" else ("B" if green == "A" else "A")
    if swap:
        expected = "B" if expected == "A" else "A"
    phrase = f"Which letter is on the {color} button? Say only the letter."
    pcm = sp.check_output(
        [
            "ffmpeg",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            f"flite=text={phrase}:voice=slt",
            "-ar",
            "16000",
            "-f",
            "s16le",
            "-",
        ]
    )
    sock = folder / "test.sock"
    receipt = folder / "receipt"
    task = folder / "task.json"
    task.write_text(
        json.dumps(
            {
                "goal": "Press only the button indicated by the spoken question.",
                "allow": {"invoke": ["A", "B"]},
                "expect": {"name": "Confirmed", "role": "label"},
            }
        )
    )
    send(worker, {"prompt": PROMPT})
    assert read(worker)["reset"]
    with process(
        sys.executable, "pilot-agent/tests/colors.py", green, expected, receipt
    ) as app:
        xid = sp.check_output(
            [
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--pid",
                str(app.pid),
                "--name",
                "^Duplex colors$",
            ],
            timeout=6,
            text=True,
        ).splitlines()[0]
        time.sleep(0.4)
        with process(
            sys.executable,
            "scripts/remote_controls.py",
            xid,
            "Duplex colors",
            "--live",
            "--allow-actions",
            "--socket",
            sock,
        ):
            for _ in range(100):
                if sock.is_socket():
                    break
                time.sleep(0.03)
            assert sock.is_socket()
            with process(
                "target/release/pilot-agent",
                task,
                "pilot-agent/examples/stream.json",
                "--write",
                "--images",
                "--socket",
                sock,
            ) as agent:
                start = time.monotonic()
                costs = []
                last = None
                past = []
                resets = 0
                text = ""
                sent = None
                turn_end = False
                for i in range(8):
                    obs = read(agent)
                    if obs.get("type") != "observation":
                        raise RuntimeError(obs.get("error", "unexpected agent reply"))
                    # In push-to-talk mode the sender explicitly closes the audio
                    # stream. Flush a padded final block at release, never earlier.
                    deadline = start + i + 1
                    if flush:
                        deadline = min(deadline, start + len(pcm) / 32000)
                        if deadline > time.monotonic():
                            time.sleep(max(0, deadline - time.monotonic()))
                            send(
                                agent,
                                {
                                    "turn": obs["observation"]["turn"],
                                    "action": {"op": "listen"},
                                },
                            )
                            obs = read(agent)
                            if obs.get("type") != "observation":
                                raise RuntimeError(
                                    obs.get("error", "missing observation")
                                )
                    if refresh:
                        with Image.open(
                            io.BytesIO(base64.b64decode(obs["png_base64"]))
                        ) as im:
                            thumb = im.convert("RGB").resize((48, 32))
                        if last is not None:
                            change = (
                                ImageChops.difference(last, thumb)
                                .convert("L")
                                .histogram()
                            )
                            if sum(change[32:]) > 0.10 * sum(change):
                                # Drop previous visual evidence. Restore only spoken
                                # context. Never dispatch a proposal during replay.
                                if len(past) > 4 or resets:
                                    send(
                                        agent,
                                        {
                                            "turn": obs["observation"]["turn"],
                                            "action": {"op": "stop"},
                                        },
                                    )
                                    sent = time.monotonic()
                                    break
                                send(worker, {"prompt": PROMPT})
                                assert read(worker)["reset"]
                                for chunk in past:
                                    send(worker, {"pcm": chunk})
                                    read(worker)
                                text = ""
                                resets += 1
                        last = thumb
                    time.sleep(max(0, deadline - time.monotonic()))
                    audio = pcm[i * 32000 : (i + 1) * 32000].ljust(32000, b"\0")
                    past.append(base64.b64encode(audio).decode())
                    send(
                        worker,
                        {
                            "png": obs["png_base64"],
                            "pcm": past[-1],
                        },
                    )
                    r = read(worker)
                    costs.append(r["ms"])
                    text += r["text"]
                    action = {"op": "listen"}
                    if r["end"] and not r["listen"]:
                        turn_end = True
                        match = re.fullmatch(r"([AB])[.!。]?", text.strip())
                        action = (
                            {"op": "invoke", "name": match[1]}
                            if match
                            else {"op": "stop"}
                        )
                    elif i == 7:
                        action = {"op": "stop"}
                    if i == 0 and swap:
                        flag = folder / "swap"
                        flag.touch()
                        for _ in range(40):
                            if not flag.exists():
                                break
                            time.sleep(0.01)
                        assert not flag.exists()
                        time.sleep(0.1)
                    send(agent, {"turn": obs["observation"]["turn"], "action": action})
                    if action["op"] != "listen":
                        sent = time.monotonic()
                        break
                result = read(agent)
                end = time.monotonic()
                log = receipt.read_text().splitlines() if receipt.exists() else []
                ok = result["ok"] and log == [expected]
                print(
                    json.dumps(
                        {
                            "green": green,
                            "swap": swap,
                            "refresh": refresh,
                            "flush": flush,
                            "resets": resets,
                            "voice": color,
                            "expected": expected,
                            "answer": text[:80],
                            "sent": log,
                            "ok": ok,
                            "error": result["error"],
                            "end": turn_end,
                            "chunk_ms": costs,
                            "speech_ms": round(len(pcm) / 32),
                            "decision_after_speech_ms": round(
                                1000 * (sent - start) - len(pcm) / 32
                            ),
                            "receipt_ms": round(1000 * (end - start)),
                        }
                    ),
                    flush=True,
                )
                return ok


if __name__ == "__main__":
    model = sys.argv[1]
    if model not in {"mini", "venus"}:
        raise ValueError("expected mini or venus")
    with process(
        "ssh",
        "-T",
        "bw",
        "cd ~/desktop-pilot-live && CUDA_VISIBLE_DEVICES=0 "
        "HF_HUB_OFFLINE=1 OMP_NUM_THREADS=4 timeout 180 mini-venv/bin/python -u "
        f"agent-av/mini_duplex.py {model}",
    ) as worker:
        print(json.dumps(read(worker)), flush=True)
        passed = 0
        cases = [
            (a, b, False)
            for a, b in [("A", "green"), ("A", "red"), ("B", "red"), ("B", "green")]
        ]
        cases.extend([("A", "green", True), ("B", "green", True)])
        for green, color, swap in cases:
            with tempfile.TemporaryDirectory() as tmp:
                passed += test(
                    worker,
                    green,
                    color,
                    Path(tmp),
                    swap,
                    "--refresh" in sys.argv[2:],
                    "--flush" in sys.argv[2:],
                )
        print(f"{model}: {passed}/{len(cases)}", flush=True)
        sys.exit(0 if passed == len(cases) else 1)
