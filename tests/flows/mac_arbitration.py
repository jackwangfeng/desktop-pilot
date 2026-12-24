"""Run in a private Mac bench using the saved mac_auto fixture and skill library."""

import json
import os
import signal
import subprocess as sp
import sys
import time
from pathlib import Path

from mac_skills import BIN, CLI


def run(port, fixture, out):
    root = out.parent / "auto_batch"
    manifest = json.loads((root / "replay" / "cases.json").read_text())
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    for mode in ["background", "takeover", "focus", "foreground", "alias", "model"]:
        resume = mode in ("alias", "model")
        case = manifest["cases"][4 if resume else 5]
        if resume:
            case["actions"][1] = "Preview"
        stamp = out / (mode + ".events")
        if (
            sp.run(
                ["pgrep", "-x", "FixtureApp"], stdout=sp.DEVNULL, check=False
            ).returncode
            != 1
        ):
            raise RuntimeError("fixture already running")
        sp.run(
            [
                "open",
                "-n",
                "--env",
                "FLOW_KIND=Random",
                "--env",
                "FLOW_LOG=" + str(stamp),
                "--env",
                "FLOW_SPEC=" + json.dumps({k: case[k] for k in ("fields", "actions")}),
                fixture,
            ],
            check=True,
        )
        time.sleep(1)
        pid = int(sp.check_output(["pgrep", "-x", "FixtureApp"]))

        def owns(pid=pid):
            return sp.check_output(
                ["ps", "-p", str(pid), "-o", "comm="], text=True
            ).startswith(str(fixture) + "/")

        if not owns():
            raise RuntimeError("wrong app")
        try:
            (xid,) = [
                int(w["xid"])
                for w in json.loads(sp.check_output([CLI, "--local", "list_windows"]))[
                    "windows"
                ]
                if int(w["pid"]) == pid and w["fits"]
            ]
            args = [
                BIN / "pilot-resident",
                port,
                "coder390",
                "--write",
                "--skills",
                root / "library",
            ]

            def behind():
                sp.run(["open", "-a", "iTerm"], check=True)
                time.sleep(0.5)
                assert (
                    sp.check_output(["./front"], text=True).strip()
                    == "com.googlecode.iterm2"
                )

            if mode == "background":
                args.append("--background")
                behind()
            with sp.Popen(
                args, stdin=sp.PIPE, stdout=sp.PIPE, text=True, env=env
            ) as proc:

                def send(req):
                    print(json.dumps(req), file=proc.stdin, flush=True)
                    return json.loads(proc.stdout.readline())

                try:
                    ready = send({"op": "prepare", "window": xid})
                    if not ready.get("ready"):
                        print(mode, ready, flush=True)
                        continue
                    if mode == "focus":
                        behind()
                    if mode == "takeover":
                        sp.run(["./front", "move", str(pid)], check=True)
                        time.sleep(0.2)
                    req = {
                        "op": "auto",
                        "window": xid,
                        "role": "label",
                        "anchor": "Workspace",
                        "values": case["values"],
                        "task": {
                            "goal": case["goal"],
                            "allow": manifest["allow"],
                            "expect": {"name": "Completed", "role": "label"},
                        },
                        "request_id": out.name + "-" + mode,
                    }
                    if resume:
                        req["resume"] = {
                            "Review": ["Preview"]
                            if mode == "alias"
                            else ["Inspect", "Preview"]
                        }
                    result = send(req)
                    duplicate = send(req)
                    (out / mode).write_text(json.dumps(result))
                    front = sp.check_output(["./front"], text=True).strip()
                    events = (
                        [s.split(" ", 2)[1:] for s in stamp.read_text().splitlines()]
                        if stamp.exists()
                        else []
                    )
                    expected = "|".join(
                        case["values"].get(k, "") for k in case["fields"]
                    )
                    ok = (
                        (
                            result.get("ok")
                            and events == [[a, expected] for a in case["actions"]]
                            and (
                                mode != "background" or front == "com.googlecode.iterm2"
                            )
                        )
                        if mode in ("background", "foreground", "alias", "model")
                        else (result.get("error") == "user_takeover" and not events)
                    )
                    ok = ok and duplicate.get("error") == "duplicate_request"
                    if resume:
                        ok = (
                            ok
                            and result.get("skill_mode") == "resume"
                            and result.get("requests") == int(mode == "model")
                        )
                    print(
                        mode,
                        ok,
                        result.get("error"),
                        front,
                        duplicate.get("error"),
                        events,
                        flush=True,
                    )
                finally:
                    proc.stdin.close()
        finally:
            if owns():
                os.kill(pid, signal.SIGTERM)
            time.sleep(0.4)


if __name__ == "__main__":
    run(sys.argv[2], Path(sys.argv[3]).resolve(), Path(sys.argv[4]).resolve())
