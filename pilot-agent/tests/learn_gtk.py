"""Real GTK/AT-SPI demonstration, fresh windows and independent receipts."""

import argparse
import json
import subprocess as sp
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def service(*args):
    with sp.Popen(args) as child:
        try:
            yield child
        finally:
            child.terminate()


def exercise(folder, port):
    name = "Offline lab"
    plan = folder / "skill.json"
    for i, text in enumerate(
        ("coral 112", "green 348", "orange 971", "blue 615", "wrong target")
    ):
        receipt = folder / f"log{i}"
        sock = folder / f"host{i}"
        task = folder / "task.json"
        cfg = folder / "model.json"
        values = folder / "values.json"
        task.write_text(
            json.dumps(
                {
                    "goal": f'Fill the field Draft with exactly "{text}", then invoke Send once.',
                    "allow": {"set_text": ["Draft"], "invoke": ["Send"]},
                    "expect": {"name": "Confirmed", "role": "label"},
                }
            )
        )
        if not i:
            provider = (
                {"provider": "openai", "port": port, "model": "coder390"}
                if port
                else {
                    "provider": "replay",
                    "actions": [
                        {"op": "set_text", "name": "Draft", "value": text},
                        {"op": "invoke", "name": "Send"},
                    ],
                }
            )
            cfg.write_text(json.dumps(provider))
            mode = [cfg, "--learn", plan, "label", name]
        else:
            values.write_text(json.dumps({"Draft": text}))
            mode = ["--skill", plan, values]
        with service(
            "/usr/bin/python3",
            "pilot-agent/tests/chat_fixture.py",
            name if i != 4 else "Another lab",
            "",
            receipt,
            str(10 + i * 12),
        ) as app:
            xid = sp.check_output(
                ["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid)],
                text=True,
                timeout=6,
            ).splitlines()[0]
            time.sleep(0.35)
            with service(
                "/usr/bin/python3",
                "scripts/remote_controls.py",
                xid,
                "Offline chat",
                "--allow-actions",
                "--live",
                "--socket",
                sock,
            ):
                for _ in range(120):
                    if sock.is_socket():
                        break
                    time.sleep(0.025)
                result = sp.run(
                    [
                        "target/release/pilot-agent",
                        task,
                        *mode,
                        "--write",
                        "--socket",
                        sock,
                    ],
                    check=False,
                    capture_output=True,
                    text=True,
                    timeout=65,
                )
                print(i, result.stdout, flush=True)
                report = json.loads(result.stdout)
                if i == 4:
                    assert (
                        report["error"] == "skill_anchor_changed"
                        and not receipt.exists()
                    )
                    continue
                assert report["ok"] and receipt.read_text().splitlines() == [text]
                if not i:
                    cfg.unlink()
                    assert text not in plan.read_text()
                    print(plan.read_text(), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int)
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp), parser.parse_args().port)
