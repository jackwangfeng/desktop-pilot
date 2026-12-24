"""Mac Chrome test adapter for an existing, pinned DesktopPilot private session."""

import argparse
import fcntl
import hashlib
import importlib
import json
import os
import re
import select
import shlex
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path

from draft import Draft, Reader, Stop

URL = "https://creator.xiaohongshu.com/publish/publish?target=image"
NAME = "dp-6to8.png"


class ChromeGuard:
    """Each request checks Chrome afresh. A dead or slow helper blocks dispatch."""

    def __init__(self, ssh):
        script = Path(__file__).with_name("chrome_guard.js").read_text()
        self.proc = subprocess.Popen(
            ssh + ["osascript -l JavaScript -e " + shlex.quote(script)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            bufsize=0,
        )
        self.times = []

    def read(self):
        start = time.monotonic()
        self.proc.stdin.write(b".")
        buf = bytearray()
        while len(buf) < 2048:
            remaining = 3 - (time.monotonic() - start)
            if (
                remaining <= 0
                or not select.select([self.proc.stdout], [], [], remaining)[0]
            ):
                raise Stop("Chrome guard timeout")
            chunk = os.read(self.proc.stdout.fileno(), 2048)
            if not chunk:
                raise Stop("Chrome guard disconnected")
            buf.extend(chunk)
            if buf.endswith(b"\n"):
                self.times.append(time.monotonic() - start)
                return buf.decode().removesuffix("\n")
        raise Stop("unexpected guard reply")

    def close(self):
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=1)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.proc.stdout.close()


class Driver:
    def __init__(self, desktop, direct, guard, tab, pool=None):
        self.desktop = desktop
        self.direct = direct
        self.check = guard
        self.pool = pool
        self.expected = f"true, {tab}, {URL}"
        self.captures = 0
        self.sends = 0

    def guard(self):
        if self.check.read() != self.expected:
            raise Stop("Chrome target changed")

    def capture(self):
        self.captures += 1
        if self.pool is None:
            self.guard()
            return self.desktop.read()
        checked = self.pool.submit(self.guard)
        frame = self.desktop.read()
        checked.result()
        return frame

    def send(self, events):
        self.guard()
        self.sends += 1
        self.desktop.read(events)

    def click(self, point):
        x, y = point
        if not (440 <= x <= 1050 and 185 <= y < 620):
            raise Stop("outside editor or upload area")
        self.send([self.direct.click(x, y)])

    def text(self, text):
        events = self.direct.type_text(text)
        for i in range(0, len(events), 3):
            self.send(events[i : i + 3])

    def scroll_top(self):
        self.send([{"kind": "scroll", "x": 1030, "y": 617, "dy": -600}])

    def accept_path(self):
        self.send([self.direct.key("enter")])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mac", required=True)
    parser.add_argument("--tab", type=int, required=True)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--cover", required=True, type=Path)
    parser.add_argument("--proof", type=Path)
    parser.add_argument(
        "--caption", type=Path, help="JSON title and body for visual review"
    )
    parser.add_argument("--remote-name", default=NAME)
    parser.add_argument("--expected-drafts", type=int, default=0)
    args = parser.parse_args()
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{1,16}\.png", args.remote_name):
        raise Stop("invalid remote filename")
    caption = None
    if args.caption is not None:
        caption = json.loads(args.caption.read_text(encoding="utf-8"))
        if (
            not isinstance(caption, dict)
            or set(caption) != {"title", "body"}
            or not args.proof
        ):
            raise Stop("caption requires title, body and --proof")
        Draft.validate_caption(**caption)
    if args.proof and args.proof.exists():
        raise Stop("proof already exists")
    if args.proof:
        args.proof = args.proof.absolute()
    os.umask(0o077)
    image = args.cover.read_bytes()
    if not image.startswith(b"\x89PNG\r\n\x1a\n"):
        raise Stop("expected PNG")
    state = args.state.resolve()
    if state.stat().st_uid != os.getuid() or state.stat().st_mode & 0o022:
        raise Stop("need a private session directory")
    os.chdir(state)
    sys.path.insert(0, str(state))
    direct = importlib.import_module("direct")
    with ExitStack() as stack:
        lock = stack.enter_context(open("lock", "a"))
        for _ in range(100):
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                time.sleep(0.05)
        else:
            raise Stop("desktop in use")
        temp = stack.enter_context(tempfile.TemporaryDirectory())
        ssh = [
            "ssh",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=4",
            "-S",
            temp + "/guard",
        ]
        subprocess.run(ssh + ["-MNf", "--", args.mac], check=True, timeout=8)
        stack.callback(
            subprocess.run,
            ssh + ["-O", "exit", "--", args.mac],
            stderr=subprocess.DEVNULL,
            timeout=5,
        )
        ssh.extend(["--", args.mac])
        digest = (
            subprocess.check_output(
                ssh + ["shasum -a 256 /tmp/" + args.remote_name], timeout=5
            )
            .decode()
            .split()[0]
        )
        if digest != hashlib.sha256(image).hexdigest():
            raise Stop("cover mismatch")
        desktop = direct.Mac.__new__(direct.Mac)
        with socket.socket(socket.AF_UNIX) as c:
            c.settimeout(3)
            c.connect("session")
            desktop.token = c.recv(128).decode()
        desktop.f = stack.enter_context(direct.connect())
        desktop.seq = None
        checker = ChromeGuard(ssh)
        stack.callback(checker.close)
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=1))
        driver = Driver(desktop, direct, checker, args.tab, pool)
        reader = Reader()
        stack.callback(reader.close)
        draft = Draft(driver, reader)
        start = time.monotonic()
        draft.upload(args.remote_name, args.expected_drafts)
        upload = time.monotonic()
        status = (
            draft.fill_for_review(**caption)
            if caption
            else draft.fill("桌面视觉测试", "这是一条测试笔记")
        )
        filled = time.monotonic()
        print(
            json.dumps(
                {
                    "status": status,
                    "captures": driver.captures,
                    "sends": driver.sends,
                    "guard_calls": len(checker.times),
                    "guard_sum_ms": round(sum(checker.times) * 1000),
                    "ocr_calls": reader.calls,
                    "cache_hits": reader.hits,
                    "ocr_sum_ms": round(reader.us / 1000),
                    "upload_ms": round(1000 * (upload - start)),
                    "fill_ms": round(1000 * (filled - upload)),
                    "total_ms": round(1000 * (filled - start)),
                }
            )
        )
        if args.proof:
            frame = driver.capture().crop(
                (438, 180, 1730, 855) if caption else (438, 180, 1300, 691)
            )
            with args.proof.open("xb") as out:
                frame.save(out, "PNG")


if __name__ == "__main__":
    main()
