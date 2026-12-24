"""One fresh GTK desktop per run. Both engines use the same independent oracle."""

import json
import os
import subprocess as sp
import sys
import time
import traceback
from contextlib import ExitStack, contextmanager
from pathlib import Path

kind, variant, engine = sys.argv[1:]
folder = Path(os.environ["RUN"])
token = os.environ.pop("FREEFALL_OWNER_TOKEN")
port = int(os.environ["BW_PORT"])
case = folder.parent / kind
index = ["learn", "new", "layout"].index(variant)
word = ["birch", "olive", "maple"][index]
number = ["241", "638", "752"][index]
second = ["rome", "lima", "oslo"][index]
values = {
    "single": {"Title": word},
    "form": {"City": second, "Team": word},
    "menu": {},
    "rename": {"New name": word + ".txt"},
    "transfer": {"Project": word, "Ticket": number},
    "order": {"Item": word, "Quantity": number, "Location": second},
}[kind]
action = {"single": "Preview", "rename": "Rename", "menu": "Tools"}.get(kind, "Apply")
steps = ["Tools", "Export"] if kind == "menu" else [action]
goal = ", then ".join(f'fill {k} with exactly "{v}"' for k, v in values.items())
goal += (", then " if values else "") + ", then ".join(
    "press " + a + " once" for a in steps
)
if kind == "transfer":
    goal = "Copy the Project and Ticket values from Reference to the matching fields in Workstation, then press Apply once"
goal += ". Stop when Completed appears."
report = {
    "kind": kind,
    "variant": variant,
    "engine": engine,
    "goal": goal,
    "verified": False,
    "steps": [],
}
case.mkdir(exist_ok=True)


@contextmanager
def process(args, **kw):
    p = sp.Popen(args, **kw)
    try:
        yield p
    finally:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=2)
            except sp.TimeoutExpired:
                p.kill()
                p.wait()


def launch(stack, app, name):
    child = stack.enter_context(
        process(["/usr/bin/python3", "tests/flows/fixture.py", app, folder, variant])
    )
    xid = sp.check_output(
        ["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(child.pid)],
        text=True,
        timeout=8,
    ).splitlines()[0]
    time.sleep(0.35)
    if engine == "drive":
        return xid, None
    return xid, bridge(stack, xid, app, name)


def bridge(stack, xid, app, name):
    sock = folder / (app + ".sock")
    args = [
        "/usr/bin/python3",
        "scripts/remote_controls.py",
        xid,
        name,
        "--live",
        "--socket",
        sock,
    ]
    if app != "source":
        args += ["--allow-actions"]
    host = stack.enter_context(process(args))
    for _ in range(200):
        if sock.is_socket():
            return sock
        if host.poll() is not None:
            break
        time.sleep(0.02)
    raise RuntimeError("host failed")


def run_dp(sock, reference, stack, xid):
    params = values.copy()
    if reference:
        obs = sp.run(
            ["target/release/pilot-cli", reference, "session"],
            text=True,
            input='{"op":"observe","controls_only":true}\nquit\n',
            capture_output=True,
            timeout=10,
            check=True,
        )
        rows = json.loads(obs.stdout.splitlines()[0])["controls"]
        labels = [r["name"] for r in rows if r["role"] == "label"]
        assert (
            labels[0] == "Reference sheet"
            and labels[1] == "Project"
            and labels[3] == "Ticket"
        )
        params = {"Project": labels[2], "Ticket": labels[4]}
    for n, button in enumerate(steps):
        if n:
            time.sleep(
                0.30
            )  # Let the panel finish opening before binding the next frame.
            sock = bridge(stack, xid, "phase" + str(n), "Workstation")
        prompt = goal
        if reference:
            prompt = f'Fill Project with exactly "{params["Project"]}", then fill Ticket with exactly "{params["Ticket"]}", then press Apply once.'
        if kind == "menu":
            prompt = "Press " + button + " once."
        expect = "Tools open" if button == "Tools" else "Completed"
        task = {
            "goal": prompt,
            "allow": {"set_text": list(params), "invoke": [button]},
            "expect": {"name": expect, "role": "label"},
        }
        (folder / "task").write_text(json.dumps(task))
        skill = case / f"{n}.skill"
        if engine == "replay":
            if not (case / "verified").exists():
                report["error"] = "no_verified_skill"
                return
            (folder / "params").write_text(json.dumps(params))
            options = ["--skill", skill, folder / "params"]
        else:
            cfg = folder / "model"
            cfg.write_text(
                json.dumps({"provider": "openai", "model": "coder390", "port": port})
            )
            options = [cfg]
            if engine == "learn":
                options += ["--learn", skill, "label", "Offline workstation"]
        ret = sp.run(
            [
                "target/release/pilot-agent",
                folder / "task",
                *options,
                "--write",
                "--socket",
                sock,
            ],
            check=False,
            text=True,
            capture_output=True,
            timeout=66,
        )
        r = json.loads(ret.stdout)
        report["steps"].append(r)
        if not r["ok"] or (engine == "learn" and not r.get("skill_saved")):
            report["error"] = r.get("error") or "not_saved"
            return
    report["status"] = "done"


def run(stack):
    (folder / "draft.txt").write_text("fixture " + number)
    ref = None
    if kind == "transfer":
        (folder / "project").write_text(word)
        (folder / "ticket").write_text(number)
        _, ref = launch(stack, "source", "Reference")
    xid, sock = launch(stack, kind, "Workstation")
    sp.run(["xdotool", "windowfocus", "--sync", xid], check=True)
    sp.run(["xdotool", "mousemove", "3", "3"], check=True)
    time.sleep(0.25)
    if engine == "drive":
        env = dict(
            os.environ, HOME=str(folder.parent / "home"), FREEFALL_OWNER_TOKEN=token
        )
        client = stack.enter_context(
            process(
                ["target/drive-xvfb", "--consent-xvfb-bw"],
                env=env,
                stdin=sp.PIPE,
                stdout=sp.PIPE,
                text=True,
            )
        )
        if client.stdout.readline().strip() != "READY":
            raise RuntimeError("Drive session refused")
    start = time.monotonic_ns()
    if engine == "drive":
        report["status"] = client.communicate(goal + "\n", timeout=36)[0].strip()
    else:
        run_dp(sock, ref, stack, xid)
    report["return_ms"] = round((time.monotonic_ns() - start) / 1e6)
    time.sleep(0.5)
    events = folder / "events"
    actions = (
        [json.loads(l) for l in events.read_text().splitlines()]
        if events.exists()
        else []
    )
    report["events"] = actions
    ok = [a[1] for a in actions] == steps and actions[-1][2] == values
    if kind == "rename":
        dest = folder / values["New name"]
        ok = (
            ok
            and not (folder / "draft.txt").exists()
            and dest.is_file()
            and dest.read_text() == "fixture " + number
        )
    report["verified"] = bool(ok)
    if ok:
        report["app_ms"] = round((actions[-1][0] - start) / 1e6)
        if engine == "learn" and report.get("status") == "done":
            (case / "verified").touch()


try:
    with ExitStack() as stack:
        run(stack)
except Exception:  # noqa: BLE001 - preserve failed trials for the scorer
    report["error"] = traceback.format_exc()
    print(report["error"])
(folder / "result.json").write_text(json.dumps(report, indent=2))
print(
    kind,
    variant,
    engine,
    report["verified"],
    report.get("app_ms"),
    report.get("status"),
    str(report.get("error", ""))[-100:],
)
