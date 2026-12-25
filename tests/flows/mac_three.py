"""Mac executor-only comparisons. Run from a dedicated, authorized desktop."""
import hashlib
import itertools
import json
import os
import random
import signal
import subprocess as sp
import sys
import time
from contextlib import ExitStack
from pathlib import Path

from mac_mini import click, receive, send
from mac_routines import now
from mac_skills import CLI

FIXTURE = Path("mini71742/FixtureApp.app").resolve()
FF = os.environ.get("PILOT_BENCH_FF", "app/.build/release/freefall-client")
MINI = "mini71742/run"


def cases(seed):
    rng = random.Random(seed)
    orders = list(itertools.permutations(["dp", "ff", "mini"])) * 10
    rng.shuffle(orders)
    for i, group in enumerate(["single", "pair", "triple", "steps", "move", "delay"] * 10):
        if group in ("move", "delay"):
            fields = ["Search"]
            actions = ["Search", "Details", "Preview", "Finish"]
        else:
            fields = rng.sample("Editor Title Owner Team Plant Item Region Route Vendor City Code Color".split(),
                                dict(single=1, pair=2, triple=3, steps=2)[group])
            actions = rng.sample("Show View Check Review Finish Save Inspect Next Find Export".split(),
                                 3 if group == "steps" else 1)
        values = rng.sample("June Aspen Brook Cedar Elm Rome Snow Fern Blue Mint Rose Pine".split(), len(fields))
        yield dict(group=group, fields=fields, actions=actions, values=values,
                   shift=str((i // 6) % 2), order=orders[i])


def fixture_windows():
    # LaunchServices may close the read-only helper during startup. Only
    # retry this lookup before timing or opening any writer, never an action.
    for attempt in range(2):
        try:
            output = sp.check_output([CLI, "--app", "list_windows"], timeout=5, stderr=sp.PIPE)
        except sp.CalledProcessError as exc:
            if attempt or b"app_session_closed" not in exc.stderr:
                raise
            print("retry list_windows before timing: app_session_closed", file=sys.stderr)
            time.sleep(.1)
            continue
        return json.loads(output)["windows"]


def execute(pid, case, engine, ctx):
    (xid,) = [str(w["xid"]) for w in fixture_windows()
        if w["pid"] == pid and w["fits"]]
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    env.update(PILOT_LOCAL_AX_ONLY="1", PILOT_AX_TRANSITIONS="1")

    def start(args):
        child = ctx.enter_context(sp.Popen(args, stdin=sp.PIPE, stdout=sp.PIPE, text=True, env=env))
        ctx.callback(child.stdin.close)
        return child

    before = now()
    if engine in ("dp", "mini"):
        ax = start([CLI, "--app", "auto", xid] + (["--write"] if engine == "dp" else []) + ["session"])

        def exchange(req):
            reply = json.loads(send(ax, json.dumps(req)))
            if not reply["ok"]:
                raise ValueError(reply["error"])
            return reply

        route = exchange({"op":"route"})
        if route["pid"] != pid or route["scope"] != "application":
            raise RuntimeError("wrong scope")
    if engine != "dp":
        worker = start([FF if engine == "ff" else MINI, str(pid)])
        assert receive(worker) == "READY"
    plan = list(zip(case["fields"], case["values"])) + [(a, None) for a in case["actions"]]
    ready = now()
    for name, value in plan:
        deadline = now() + 1.5
        op = "invoke" if value is None else "set_text"
        while True:
            if now() >= deadline:
                raise TimeoutError("control timeout")
            if engine == "ff":
                result = send(worker, json.dumps([name] if value is None else [name, value]))
                if result == "OK":
                    break
                if result != "MISSING":
                    raise ValueError(result)
            else:
                try:
                    frame = exchange({"op": "observe", "controls_only": True})
                except ValueError as err:
                    if str(err) != "unstable_window":
                        raise
                    time.sleep(.01)
                    continue
                if frame["window"]["pid"] != pid or frame["window"]["title"] != "FixtureApp":
                    raise RuntimeError("target changed")
                matches = [c for c in frame["controls"] if c["name"] == name and op in c["actions"]]
                if len(matches) > 1:
                    raise RuntimeError("ambiguous target")
                if matches:
                    c = matches[0]
                    if engine == "mini":
                        assert send(worker, click(c)) == "OK"
                        if value is not None:
                            assert send(worker, "type " + json.dumps(value)) == "OK"
                    else:
                        req = dict(op=op, id=c["id"], frame=frame["frame"])
                        if value is not None:
                            req["value"] = value
                        exchange(req)
                    break
            time.sleep(.01)
    return before, ready


def trial(root, i, case, engine, runner=execute):
    stamp = root / f"{i}-{engine}.events"
    variant = case["group"] in ("move", "delay")
    config = dict(KIND="Wizard" if variant else "Random", LOG=str(stamp), SHIFT=case["shift"])
    if variant:
        config["WIZARD_VARIANT"] = case["group"]
    else:
        config["SPEC"] = json.dumps({k: case[k] for k in ("fields", "actions")})
    if sp.call(["pgrep", "-x", "FixtureApp"], stdout=sp.DEVNULL) != 1:
        raise RuntimeError("fixture already running")
    sp.run(["open", "-n", *[x for k,v in config.items() for x in ("--env", f"FLOW_{k}={v}")],
            FIXTURE], check=True)
    for _ in range(80):
        if Path(str(stamp) + ".positions").exists():
            break
        time.sleep(.025)
    pid = int(sp.check_output(["pgrep", "-x", "FixtureApp"], text=True))

    def owns():
        return sp.check_output(["ps", "-p", str(pid), "-o", "comm="], text=True).strip().startswith(str(FIXTURE) + "/")

    if not owns():
        raise RuntimeError("wrong fixture")
    try:
        time.sleep(.24)
        if sp.check_output(["./front"], text=True).strip() != "ai.freefall.fixture":
            raise RuntimeError("fixture not in front")
        error = None
        start = ready = None
        try:
            with ExitStack() as ctx:
                start, ready = runner(pid, case, engine, ctx)
        except (AssertionError, ValueError, TimeoutError, BrokenPipeError, RuntimeError) as exc:
            error = type(exc).__name__ + ":" + str(exc)[:80]
        time.sleep(.18)
        rows = [s.split(" ",2) for s in stamp.read_text().splitlines()] if stamp.exists() else []
        verified = [r[1] for r in rows] == case["actions"] and all(
            r[2].split("|") == case["values"] for r in rows)
        passed = verified and not error and float(rows[0][0]) >= start
        return dict(i=i, group=case["group"], engine=engine, start=start, ready=ready, error=error,
                    verified=verified, passed=passed, traps=sum(r[1]=="Trap" for r in rows),
                    active_ms=round((float(rows[-1][0])-ready)*1000,1) if passed else None,
                    ms=round((float(rows[-1][0])-start)*1000,1) if passed else None)
    finally:
        if owns():
            os.kill(pid, signal.SIGTERM)
        for _ in range(50):
            if sp.call(["pgrep","-x","FixtureApp"],stdout=sp.DEVNULL) == 1:
                break
            time.sleep(.02)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("assertions required")
    root = Path(sys.argv[1]).resolve()
    root.mkdir(mode=0o700)
    sample = list(cases(int(sys.argv[2])))[:int(sys.argv[3])]
    (root / "cases.json").write_text(json.dumps(sample))
    paths = [CLI, FF, MINI, FIXTURE / "Contents/MacOS/FixtureApp", __file__]
    (root / "hashes.json").write_text(json.dumps({str(p):hashlib.sha256(Path(p).read_bytes()).hexdigest() for p in paths}))
    for i, case in enumerate(sample):
        for engine in case["order"]:
            print(json.dumps(trial(root,i,case,engine)),flush=True)
