"""Poll verified WeChat windows, bringing one exposed title bar forward when needed."""

import fcntl
import hashlib
import socket
import time
from pathlib import Path

from layout import positions
from stack import Scheduler, bring, snapshot


def digest(im, r):
    return hashlib.sha256(im.crop(r).tobytes()).hexdigest()


scheduler = Scheduler()
cached = {}
paused = set()


def probe():
    from direct import Mac, connect

    with open("lock", "a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        with socket.socket(socket.AF_UNIX) as c:
            c.settimeout(2)
            c.connect("session")
            m = Mac.__new__(Mac)
            m.token = c.recv(128).decode()
        with connect() as m.f:
            m.seq = None
            im = m.read(observe=True)
            wins, fg, signals = snapshot()
            now = time.monotonic()
            result = {}
            eligible = {}
            for g in positions:
                suffix = "" if g == "1" else g
                w = wins.get(g)
                if not w:
                    result[g] = "paused: window"
                elif Path("pending" + suffix).exists():
                    result[g] = "pending"
                elif not m.controllable or not fg or not w["tab"]:
                    changed = signals.get(str(w["id"])) != scheduler.seen.get(g)
                    result[g] = ("read-only" if not m.controllable else "covered") + (
                        " changed" if changed else " waiting"
                    )
                else:
                    eligible[g] = w
                    result[g] = "background" if str(w["id"]) in signals else "polling"
                    if g in paused:
                        result[g] = "paused: target"
                    if g in scheduler.dirty:
                        if (
                            cached.get(g) == Path("last" + suffix).read_text()
                            or now >= scheduler.due[g]
                        ):
                            scheduler.dirty.discard(g)
                        else:
                            result[g] = "changed"
            g = scheduler.choose(eligible, signals, now)
            if g:
                suffix = "" if g == "1" else g
                w = wins[g]
                try:
                    im, (_, _, hd, body) = bring(m, g, im, w)
                    if digest(im, hd) != Path("approved" + suffix).read_text():
                        raise ValueError("paused")
                    paused.discard(g)
                    result[g] = "background" if str(w["id"]) in signals else "polling"
                    cached[g] = digest(im, body)
                    dirty = cached[g] != Path("last" + suffix).read_text()
                    scheduler.observed(g, w, signals, now, dirty)
                    Path("sample" + suffix).write_text(f"{time.time():.3f} {w['id']}")
                    if dirty:
                        result[g] = "changed"
                except ValueError:
                    paused.add(g)
                    scheduler.observed(g, w, signals, now, False)
                    scheduler.due[g] = now + 4
                    result[g] = "paused: target"
            return result


def pump(stop, wakes, states):
    count = 0
    last = time.monotonic()
    worst = 0
    while not stop.is_set():
        try:
            result = probe()
        except (Exception, SystemExit) as e:  # noqa: BLE001 - keep sampler alive across transport failures
            result = dict.fromkeys(positions, "error " + type(e).__name__)
        now = time.monotonic()
        worst = max(worst, now - last)
        last = now
        count += 1
        for k, state in result.items():
            if states.get(k) != state or state == "changed":
                wakes[k].set()
            states[k] = state
        if count % 12 == 0:
            Path("capture-status").write_text(
                f"{time.strftime('%F %T')} scans={count} max_gap={worst:.3f}s"
            )
            worst = 0
        stop.wait(1 if any(s.startswith("error") for s in result.values()) else 0.32)
