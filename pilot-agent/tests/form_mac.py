"""Exercise only a disposable Freefall FixtureApp with a lab-built local host.

Arguments are the exact FixtureApp.app and pilot-cli paths. Run with no other
FixtureApp instance. Never point this at an interactive application.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def check(case, window, cli):
    args = [cli, "--local", str(window["xid"])]
    if case != "readonly":
        args.append("--write")
    with subprocess.Popen(
        [*args, "session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        text=True, env=dict(os.environ, PILOT_LOCAL_AX_ONLY="1")
    ) as child:
        def send(op, **extra):
            child.stdin.write(json.dumps(dict(op=op, **extra)) + "\n")
            child.stdin.flush()
            return json.loads(child.stdout.readline())

        def snapshot():
            for _ in range(3):
                view = send("observe", controls_only=True)
                if view.get("error") != "unstable_window":
                    break
            require(view["ok"] and view["window"]["pid"] == window["pid"], "wrong window")
            return view

        def action(view, op):
            item, = [r for r in view["controls"]
                     if r["name"] == "Search" and op in r["actions"]]
            fields = {"value": "Orchid"} if op == "set_text" else {}
            return send(op, frame=view["frame"], id=item["id"], **fields)

        try:
            view = snapshot()
            if case == "expired":
                time.sleep(2.15)
            if case == "second_fill":
                require(action(view, "set_text")["ok"], "first write failed")
                view = snapshot()
            op = "invoke" if case == "early_submit" else "set_text"
            reply = action(view, op)
            require(reply["ok"] is False, "unexpectedly accepted " + case)
            print(case, reply.get("error"), flush=True)
        finally:
            child.stdin.close()


def main():
    bundle = Path(sys.argv[1]).resolve(strict=True)
    cli = Path(sys.argv[2]).absolute()
    require(bundle.name == "FixtureApp.app" and cli.name == "pilot-cli", "wrong executable")
    require(subprocess.run(["pgrep", "-x", "FixtureApp"], stdout=subprocess.DEVNULL).returncode == 1,
            "close other fixture instances")
    subprocess.run(["open", "-n", bundle], check=True)
    time.sleep(1)
    windows = json.loads(subprocess.check_output([cli, "--local", "list_windows"]))["windows"]
    window, = [w for w in windows if w["app"] == "FixtureApp" and w["fits"]]
    pid = window["pid"]

    def matches():
        path = subprocess.check_output(["ps", "-p", str(pid), "-o", "comm="], text=True).strip()
        return path == str(bundle / "Contents/MacOS/FixtureApp")

    require(matches(), "fixture path mismatch")
    try:
        for case in ("readonly", "early_submit", "expired", "second_fill"):
            check(case, window, cli)
    finally:
        if matches():
            os.kill(pid, 15)


if __name__ == "__main__":
    main()
