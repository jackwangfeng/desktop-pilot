"""Run via tests/check.sh inside a fresh Xvfb display."""
import contextlib
import json
import math
import os
import select
import signal
import subprocess as sp
import sys
import time

windows = "--wine" in sys.argv
exe = (["wine", "target/x86_64-pc-windows-gnu/release/desktop-pilot.exe"]
       if windows else ["target/release/desktop-pilot"])
title = "Pilot Demo"
wait = dict(op="wait_window", title=title, timeout_ms=6000 if windows else 1500)
click = dict(op="click", x=240, y=223, button="left")
closed = dict(op="wait_closed", timeout_ms=6000 if windows else 1500)


def request(actions, target=None, timeout=8000):
    return json.dumps(dict(actions=actions, target=target, timeout_ms=timeout)).encode()


def call(actions, target=None, timeout=8000, error=None):
    p = sp.run(exe, input=request(actions, target, timeout), stdout=sp.PIPE, timeout=12)
    r = json.loads(p.stdout)
    assert r["ok"] == (p.returncode == 0) and r.get("error") == error, r
    return r


@contextlib.contextmanager
def fixture(name=title):
    with sp.Popen(exe + ["--fixture", name], stdout=sp.PIPE) as p:
        try:
            assert select.select([p.stdout], [], [], 20)[0], "fixture startup timeout"
            line = p.stdout.readline().split()
            assert line and line[0] == b"ready", line
            p.target = dict(id=int(line[1]), title=name)
            p.ready = None if windows else int(line[2])
            yield p
        finally:
            if p.poll() is None:
                p.kill()


def failures():
    with fixture("Sentinel") as guard:
        for name, actions, timeout in [
            ("step_timeout", [dict(wait, timeout_ms=60), click], 2000),
            ("total_timeout", [wait, click], 60),
            ("invalid_request", [dict(wait, extra=True)], 500),
            ("invalid_wait", [wait, click, dict(closed, timeout_ms=0)], 500),
            ("out_of_bounds", [wait, dict(click, x=-1)], 500),
            ("invalid_limits", [wait]*65, 500)
        ]:
            call(actions, timeout=timeout, error=name)
        with fixture() as a:
            assert call([wait, dict(click, x=480), click], error="out_of_bounds")["failed_index"] == 1
            with fixture() as b:
                call([wait, click], error="ambiguous")
                call([click], a.target, error="ambiguous")
                assert b.poll() is None
            with fixture("Cover") as b:
                call([click], a.target, error="occluded")
                time.sleep(.04)
                assert b.poll() is None
            assert a.poll() is None
        call([click], a.target, error="target_gone")
        if not windows:
            with sp.Popen(exe, stdin=sp.PIPE, stdout=sp.PIPE) as p:
                p.stdin.write(request([wait, click]))
                p.stdin.close()
                time.sleep(.05)
                p.send_signal(signal.SIGINT)
                assert p.wait(2) == 1
                assert json.load(p.stdout)["error"] == "cancelled"
        assert guard.poll() is None
    print("Negative checks passed")


def trial(split):
    with fixture() as p:
        start = time.monotonic_ns()
        if split:
            first = call([wait])
            assert first["window_id"] == p.target["id"]
            steps = call([click], p.target)["steps"]
            call([closed], p.target)
        else:
            steps = call([wait, click, closed])["steps"]
        end = time.monotonic_ns()
        assert p.wait(4) == 0, "fixture did not confirm click"
        if windows:
            return [(end-start)/1e6]
        sent = next(s["input_ns"] for s in steps if s["op"] == "click")
        destroyed = int(p.stdout.readline().split()[1])
        assert p.ready <= sent <= destroyed
        return [(end-start)/1e6, (sent-p.ready)/1e6, (destroyed-sent)/1e6]


def stats(rows):
    def pct(col, q):
        return round(sorted(col)[math.ceil(q*len(col))-1], 3)
    return {k: [pct(c, .50), pct(c, .95)]
            for k, c in zip(["e2e_ms", "ready_to_input_ms", "input_to_destroy_ms"], zip(*rows))}


def benchmark():
    samples = [[], []]
    errors = [[], []]
    startup = []
    for i in range(33):
        start = time.monotonic_ns()
        call([], error="invalid_limits")
        elapsed = (time.monotonic_ns()-start)/1e6
        if i >= 3:
            startup.append([elapsed])
        for split in (i % 2, 1-i % 2):
            try:
                row = trial(split)
                if i >= 3:
                    samples[split].append(row)
            except (AssertionError, sp.TimeoutExpired) as e:
                errors[split].append(str(e))
    print("Startup + rejected request", stats(startup))
    for i, label in enumerate(["batch", "split"]):
        print(label, len(samples[i]), "/30", 1+2*i, "calls", stats(samples[i]), errors[i])
    assert not any(errors)


if __name__ == "__main__":
    assert os.environ["DISPLAY"] == os.environ["DESKTOP_PILOT_XVFB"]
    failures()
    if "--bench" in sys.argv:
        benchmark()
    else:
        for split in (False, True):
            print("split" if split else "batch", trial(split))
