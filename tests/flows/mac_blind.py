"""Randomized native form holdout. The same unordered permissions cover all tasks."""

import json
import os
import random
import re
import signal
import subprocess as sp
import sys
import time
from pathlib import Path

from mac_routines import now, validate_positions
from mac_skills import BIN, CLI


def draw(second=False):
    rng = random.SystemRandom()
    specs = [
        ("simple", ["Keyword"], ["Lookup"]),
        ("simple", ["Topic"], ["Preview"]),
        ("medium", ["Owner", "Project"], ["Prepare"]),
        ("medium", ["City", "Route"], ["Check"]),
        ("complex", ["Item", "Store", "Region"], ["Inspect", "Continue", "Finish"]),
        ("complex", ["Title", "Team"], ["Review", "Preview", "Complete"]),
    ]
    if second:
        specs = [
            ("simple", ["Alias"], ["Verify"]),
            ("simple", ["Destination"], ["Find"]),
            ("medium", ["Carrier", "Port"], ["Inspect"]),
            ("medium", ["Artist", "Album"], ["Preview"]),
            (
                "complex",
                ["Editor", "Series", "Edition"],
                ["Prepare", "Review", "Complete"],
            ),
            ("complex", ["Category", "Color"], ["Check", "Next", "Finish"]),
        ]
    allowed = {
        "set_text": sorted({v for _, fields, _ in specs for v in fields} | {"Note"}),
        "invoke": sorted({v for _, _, actions in specs for v in actions} | {"Reset"}),
    }
    cases = []
    for i, (tier, names, actions) in enumerate(specs):
        words = rng.sample(
            [
                "Juniper",
                "Indigo",
                "Summit",
                "Jasper",
                "Sparrow",
                "Sunset",
                "Forest",
                "Vega",
                "Cedar",
                "Mercury",
                "Apricot",
                "Willow",
                "Coral",
                "Iris",
                "Sparrowhawk",
                "Tango",
            ],
            len(names),
        )
        values = dict(zip(names, words))
        fields = names.copy()
        if len(fields) < 3:
            fields.append("Note")
        rng.shuffle(fields)
        rng.shuffle(names)
        text = " and ".join(f"{n} to {values[n]}" for n in names)
        goal = f"In FixtureApp set {text}. Leave any other fields blank. Use {actions[0]} and continue through the visible steps until Completed. Never use Reset."
        cases.append(
            {
                "tier": tier,
                "fields": fields,
                "actions": actions,
                "values": values,
                "goal": goal,
                "shift": int(i % 2),
                "first": "ff" if (i + second) % 2 else "dp",
            }
        )
    return {"allow": allowed, "cases": cases}


def freefall(port, log, goal, client=None, background=False):
    prefix = [
        "open",
        "-W",
        "-n",
        "--stdout",
        str(log),
        "--stderr",
        str(log) + ".err",
        "/Applications/Freefall Drive Test.app",
        "--args",
    ]
    extra = {}
    if client:
        prefix = [str(client)]
        extra = {"stdout": log.open("x"), "stderr": sp.STDOUT}
    try:
        child = sp.Popen(
            prefix
            + [
                "connect",
                "--mode",
                *(["background"] if background else ["drive", "--drive-consent"]),
                "--brain",
                f"ws://127.0.0.1:{port}",
                "--capture",
                "app",
                "--target-app",
                "FixtureApp",
                "--text",
                goal,
                "--once",
                "13",
            ],
            **extra,
        )
    finally:
        if client:
            extra["stdout"].close()
    deadline = time.monotonic() + 12
    start = None
    while time.monotonic() < deadline and child.poll() is None:
        if log.exists() and "input.text.append" in log.read_text():
            start = now()
            break
        time.sleep(0.001)
    child.wait(timeout=24)
    if not start:
        raise RuntimeError("Drive did not start")
    trace = log.read_text()
    return start, None, bool(re.search(r"task \d+ done", trace)), None


def trial(
    proc,
    port,
    fixture,
    folder,
    manifest,
    index,
    engine,
    skill=None,
    client=None,
    background=False,
):
    case = manifest["cases"][index]
    log = folder / f"{index}-{engine}"
    stamp = Path(str(log) + ".events")
    if (
        sp.run(["pgrep", "-x", "FixtureApp"], stdout=sp.DEVNULL, check=False).returncode
        != 1
    ):
        raise RuntimeError("another FixtureApp is active")
    sp.run(
        [
            "open",
            "-n",
            "--env",
            "FLOW_KIND=Random",
            "--env",
            "FLOW_LOG=" + str(stamp),
            "--env",
            "FLOW_SHIFT=" + str(case["shift"]),
            "--env",
            "FLOW_SPEC=" + json.dumps({k: case[k] for k in ("fields", "actions")}),
            fixture,
        ],
        check=True,
    )
    time.sleep(1)
    pid = int(sp.check_output(["pgrep", "-x", "FixtureApp"], text=True))

    def owns():
        return sp.check_output(
            ["ps", "-p", str(pid), "-o", "comm="], text=True
        ).startswith(str(fixture) + "/")

    if not owns():
        raise RuntimeError("wrong app")
    try:
        validate_positions(stamp, 2 if case["shift"] else 1)

        def front():
            return sp.check_output(["./front"], text=True).strip()

        if background:
            sp.run(["open", "-a", "iTerm"], check=True)
            time.sleep(0.5)
            if front() != "com.googlecode.iterm2":
                raise RuntimeError("foreground unavailable")
        if engine == "ff":
            start, setup, reported, error = freefall(
                port, log, case["goal"], client, background
            )
        else:
            (xid,) = [
                int(w["xid"])
                for w in json.loads(sp.check_output([CLI, "--local", "list_windows"]))[
                    "windows"
                ]
                if int(w["pid"]) == pid and w["fits"]
            ]

            def send(data):
                print(json.dumps(data), file=proc.stdin, flush=True)
                return json.loads(proc.stdout.readline())

            pre = now()
            if engine != "auto" or index % 2:
                ready = send({"op": "prepare", "window": xid})
                if not ready.get("ready"):
                    raise RuntimeError(ready)
            task = {
                "goal": case["goal"],
                "allow": manifest["allow"],
                "expect": {"name": "Completed", "role": "label"},
            }
            start = now()
            setup = round(1000 * (start - pre), 1)
            r = send(
                {
                    "op": "auto",
                    "window": xid,
                    "task": task,
                    "values": case["values"],
                    "role": "label",
                    "anchor": "Workspace",
                }
                if engine == "auto"
                else {
                    "op": "replay",
                    "window": xid,
                    "task": task,
                    "values": case["values"],
                    "skill": skill,
                }
                if skill
                else {
                    "op": "learn",
                    "window": xid,
                    "discover": True,
                    "task": task,
                    "role": "label",
                    "anchor": "Workspace",
                }
            )
            log.write_text(json.dumps(r))
            reported, error = r.get("ok"), r.get("error")
        time.sleep(0.35)
        events = (
            [l.split(" ", 2) for l in stamp.read_text().splitlines()]
            if stamp.exists()
            else []
        )
        expected = "|".join(case["values"].get(k, "") for k in case["fields"])
        ok = [e[1] for e in events] == case["actions"] and all(
            e[2] == expected for e in events
        )
        print(
            json.dumps(
                {
                    "case": index,
                    "front_kept": front() == "com.googlecode.iterm2"
                    if background
                    else None,
                    "tier": case["tier"],
                    "engine": engine,
                    "ok": ok,
                    "reported": reported,
                    "error": error,
                    "setup_ms": setup,
                    "app_ms": round(1000 * (float(events[-1][0]) - start), 1)
                    if ok
                    else None,
                }
            ),
            flush=True,
        )
    finally:
        if owns():
            os.kill(pid, signal.SIGTERM)
        time.sleep(0.35)


if __name__ == "__main__":
    if sys.argv[1] in ("draw", "draw2"):
        print(json.dumps(draw(sys.argv[1] == "draw2"), indent=2))
        sys.exit()
    port, model, fixture, out = sys.argv[1:]
    out = Path(out).resolve()
    manifest = json.loads((out / "cases.json").read_text())
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    with sp.Popen(
        [BIN / "pilot-resident", model, "coder390", "--write"],
        env=env,
        stdin=sp.PIPE,
        stdout=sp.PIPE,
        text=True,
    ) as proc:
        try:
            for i, case in enumerate(manifest["cases"]):
                for engine in [case["first"], "ff" if case["first"] == "dp" else "dp"]:
                    trial(proc, port, Path(fixture).resolve(), out, manifest, i, engine)
            if (out.parent / "blind" / "first.json").exists() and manifest["cases"][0][
                "actions"
            ] == ["Verify"]:
                import contextlib

                extra = out / "extra"
                extra.mkdir()
                with (
                    (extra / "progress").open("w") as stream,
                    contextlib.redirect_stdout(stream),
                ):
                    first = json.loads(
                        (out.parent / "blind" / "first.json").read_text()
                    )
                    trial(proc, port, Path(fixture).resolve(), extra, first, 5, "dp")
                    for group in manifest["allow"].values():
                        group.reverse()
                    for i, case in enumerate(manifest["cases"]):
                        skill = json.loads((out / f"{i}-dp").read_text()).get("skill")
                        if not skill:
                            continue
                        case["shift"] ^= 1
                        for key, value in zip(
                            case["values"], ["Peach", "Pecan", "Panda"]
                        ):
                            case["goal"] = re.sub(
                                r"\b" + case["values"][key] + r"\b", value, case["goal"]
                            )
                            case["values"][key] = value
                        trial(
                            proc,
                            port,
                            Path(fixture).resolve(),
                            extra,
                            manifest,
                            i,
                            "replay",
                            skill,
                        )
                    (extra / "cases.json").write_text(json.dumps(manifest, indent=2))
        finally:
            proc.stdin.close()
