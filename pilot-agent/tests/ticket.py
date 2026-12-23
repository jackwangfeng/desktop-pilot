"""Real GTK form, one synthetic task and an independent submission log."""

import argparse
import json
import os
import re
import subprocess as sp
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument(
    "--bw", action="store_true", help="also test a local forward to coder390"
)
parser.add_argument(
    "--tls", metavar="PRIVATE_IPV4", help="also test a short-lived AI invitation"
)
parser.add_argument(
    "--compare", type=Path, help="prior pilot-agent binary, with its sibling pilot-cli"
)
args = parser.parse_args()
cli = "target/release/pilot-cli"
agent = "target/release/pilot-agent"
task = "pilot-agent/examples/ticket.json"


@contextmanager
def service(*cmd):
    with sp.Popen(cmd, stdout=sp.PIPE, text=True) as p:
        try:
            yield p
        finally:
            p.terminate()


@contextmanager
def host(folder, xid, tls=False):
    path = folder / "local.sock"
    path.unlink(missing_ok=True)
    options = ["--direct-ai", args.tls] if tls else ["--live", "--socket", path]
    with service(
        "/usr/bin/python3",
        "scripts/remote_controls.py",
        xid,
        "Remote GTK console",
        "--allow-actions",
        *options,
    ) as p:
        if tls:
            invite = p.stdout.readline()
            assert invite.startswith("pilot+ai://")
            yield ["--invite-stdin"], invite
        else:
            for _ in range(100):
                if path.is_socket():
                    break
                time.sleep(0.03)
            assert path.is_socket()
            yield ["--socket", path], ""


def test(mode, tls, binary=agent, delay=160):
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        os.environ.update(RUN=tmp, PILOT_TEST_DELAY_MS=str(delay))
        with service("/usr/bin/python3", "tests/remote/gtk_panel.py") as app:
            xid = sp.check_output(
                ["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid)],
                timeout=6,
                text=True,
            ).splitlines()[0]
            time.sleep(0.25 if args.compare else 0.45)
            with host(folder, xid) as (target, _):
                first = json.loads(
                    sp.check_output([cli, target[1], "observe"], timeout=5)
                )
            (number,) = [
                c["name"]
                for c in first["controls"]
                if re.fullmatch(r"\d{6}", c["name"])
            ]
            config = "pilot-agent/examples/bw.json"
            if mode == "replay":
                config = folder / "replay.json"
                config.write_text(
                    json.dumps(
                        {
                            "provider": "replay",
                            "actions": [
                                {
                                    "op": "set_text",
                                    "name": "Ticket number",
                                    "value": number,
                                },
                                {"op": "invoke", "name": "Verify"},
                            ],
                        }
                    )
                )
            with host(folder, xid, tls) as (target, invite):
                cmd = [str(binary), task, config, "--write"]
                if mode == "vision" or args.compare:
                    cmd.append("--images")
                run = sp.run(
                    cmd + target,
                    input=invite,
                    text=True,
                    capture_output=True,
                    timeout=45,
                    check=False,
                )
                result = json.loads(run.stdout)
                assert number not in run.stdout and "pilot+ai://" not in run.stdout
                if args.compare:
                    result.update(agent=str(binary), delay=delay)
                print(json.dumps(dict(mode=mode, **result)), flush=True)
                assert result["ok"] and run.returncode == 0
            assert (folder / "receipt").read_text() == number
            assert (folder / "submissions").read_text().splitlines() == ["1"]
            print("PASS independent receipt, one submission", flush=True)


if args.compare:
    if args.tls or args.bw:
        parser.error("--compare uses local replay only")
    for rep in range(6):
        for delay in (0, 40, 160):
            order = [args.compare, agent]
            for binary in order if rep % 2 == 0 else reversed(order):
                test("replay", False, binary, delay)
    raise SystemExit
for tls in [False, True] if args.tls else [False]:
    for mode in ["replay", "controls", "vision"] if args.bw else ["replay"]:
        test(mode, tls)
