"""End-to-end visual routing in synthetic GTK windows. No real messaging."""

import json
import os
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from duplex import process


def trial(root, case, profile, value, request_id):
    folder = root / case
    folder.mkdir(mode=0o700)
    receipt, sock = folder / "receipt", folder / "host.sock"
    title = "Pilot Test 2" if case == "wrong" else "Pilot Test"
    (folder / "task").write_text(
        json.dumps(
            {
                "goal": f"Fill Draft with {value} then press Send once.",
                "allow": {"set_text": ["Draft"], "invoke": ["Send"]},
                "expect": {"name": "Confirmed", "role": "label"},
            }
        )
    )
    (folder / "values").write_text(json.dumps({"Draft": value}))
    with ExitStack() as ctx:
        app = ctx.enter_context(
            process(
                "env",
                "PILOT_ALT_BUTTON="
                + str(int(case in ("drift", "repair", "repaired_replay"))),
                sys.executable,
                "pilot-agent/tests/chat_fixture.py",
                title,
                "",
                receipt,
                "46" if case == "replay" else "22",
            )
        )
        xid = sp.check_output(
            [
                "xdotool",
                "search",
                "--sync",
                "--onlyvisible",
                "--pid",
                str(app.pid),
                "--name",
                "^Offline chat$",
            ],
            text=True,
            timeout=6,
        ).splitlines()[0]
        time.sleep(0.32)
        ctx.enter_context(
            process(
                sys.executable,
                "scripts/remote_controls.py",
                xid,
                "Offline chat",
                "--live",
                "--allow-actions",
                "--socket",
                sock,
            )
        )
        for _ in range(150):
            if sock.is_socket():
                break
            time.sleep(0.02)
        assert sock.is_socket()
        cmd = [
            sys.executable,
            "-B",
            "-m",
            "scripts.vision.router",
            folder / "task",
            profile,
            "--values",
            folder / "values",
            "--skills",
            root / "skills",
            "--request-id",
            request_id,
            "--memory",
            root / "db",
            "--write",
            "--socket",
            sock,
        ]
        if case == "unlearned":
            del cmd[cmd.index("--skills"):cmd.index("--memory")]
        if case == "repair":
            cmd.append("--repair")
        p = sp.run(cmd, check=False, text=True, capture_output=True, timeout=55)
        if not p.stdout:
            raise RuntimeError(p.stderr[-300:])
        report = json.loads(p.stdout)
        actual = receipt.read_text().splitlines() if receipt.exists() else []
        print(
            json.dumps({"case": case, "receipt": actual, "report": report}), flush=True
        )
        stats = report["visual_route"]
        if case == "unlearned":
            assert actual == [value] and report["ok"]
            assert stats["used"] == "bw" and stats["requests"] == 2
            assert stats["sessions"] == 0 and stats["delegations"] == 0
        elif case == "drift":
            assert (
                not actual
                and report["error"] == "skill_layout_changed"
                and stats["sessions"] == stats["requests"] == 0
            )
        elif case in ("wrong", "duplicate"):
            expected = (
                "duplicate_request" if case == "duplicate" else "skill_anchor_changed"
            )
            assert (
                not actual
                and report["error"] == expected
                and stats["sessions"] == stats["requests"] == 0
            )
        else:
            assert actual == [value] and report["ok"]
            if case in ("replay", "repaired_replay"):
                assert (
                    report["skill_mode"] == "replay"
                    and stats["sessions"] == stats["requests"] == 0
                )
            else:
                assert report["skill_mode"] == case
                assert report["skill_saved"]
                if stats["selector"]["engine"] == "bound":
                    assert stats["requests"] == 0 and stats["bound_proposals"] == 2
                else:
                    assert stats["requests"] == 2
                if stats["trigger"]["engine"] == "gpt_live":
                    assert (
                        stats["sessions"] == 1
                        and stats["delegations"]
                        and stats["closed"]
                    )


if __name__ == "__main__":
    display = os.environ["DISPLAY"]
    if not __debug__ or not display.startswith(":") or not display[1:].isdigit():
        raise SystemExit("Dedicated Xvfb required")
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text())
    assert Path(f"/proc/{pid}/exe").resolve().name == "Xvfb"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        profile = sys.argv[1]
        if profile == "--auto-bw":
            config = root / "auto-bw.json"
            policy = json.loads(Path("pilot-agent/examples/visual-auto.json").read_text())
            policy["fixed_form"] = False
            config.write_text(json.dumps(policy))
            trial(root, "unlearned", config, "Hello", None)
            sys.exit(0)
        trial(root, "wrong", profile, "Hello", "request-01")
        trial(root, "learn", profile, "Hello", "request-01")
        other = sys.argv[2] if len(sys.argv) > 2 else profile
        trial(root, "replay", other, "Bonjour", "request-02")
        trial(root, "duplicate", other, "Bonjour", "request-02")
        trial(root, "drift", other, "Hola", "request-03")
        trial(root, "repair", other, "Hola", "request-03")
        trial(root, "repaired_replay", profile, "Ciao", "request-04")
