"""Measure a dedicated Mac test window via pinned DesktopPilot TLS, no external writes."""

import argparse
import base64
import hashlib
import io
import json
import select
import socket
import ssl
import subprocess
import sys
import time

from action_loop import GuardedActions
from PIL import Image


def require(value):
    if not value:
        raise RuntimeError("fixture or authorization mismatch")


def connect(args):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.set_alpn_protocols(["pilot-hd1"])
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    with (
        socket.create_connection((args.ip, args.port), timeout=5) as raw,
        ctx.wrap_socket(raw, server_hostname=args.ip) as s,
    ):
        require(
            s.selected_alpn_protocol() == "pilot-hd1"
            and hashlib.sha256(s.getpeercert(True)).hexdigest() == args.pin
        )
        return s.makefile("rwb")


def call(f, **req):
    f.write(json.dumps(req).encode() + b"\n")
    f.flush()
    data = json.loads(f.readline(64 * 1024**2))
    require(data.get("ok") is True)
    return data


class Mac:
    def __init__(self, args):
        with connect(args) as f:
            self.token = call(
                f, op="login", password=sys.stdin.readline().rstrip("\r\n")
            )["token"]
        self.f = connect(args)
        self.seq = None

    def read(self, inputs=None):
        d = call(
            self.f,
            op="live",
            base=self.seq,
            token=self.token,
            sound="mute",
            **({"input": inputs} if inputs else {}),
        )
        require(
            d.get("desktop") and d.get("control") and (not inputs or d.get("inputOk"))
        )
        v = d["video"]
        require(v["size"] == [1920, 1080])
        if v["kind"] == "full":
            self.image = Image.new("RGB", tuple(v["size"]))
        elif (
            self.seq is None
            or v["kind"] not in ["same", "patch"]
            or v["base"] != self.seq
        ):
            raise RuntimeError("stale")
        for x, y, p in v["blocks"]:
            with Image.open(io.BytesIO(base64.b64decode(p))) as part:
                self.image.paste(part, (x, y))
        self.seq = v["seq"]
        return self.image.copy()


def key(k):
    return {"kind": "key", "key": k}


def state(im):
    x, y = im.width // 2, im.height // 2
    r, g, b = im.getpixel((x, y))
    if b > 180 and r < 70 and g < 90:
        return 0
    if r > 190 and g > 60 and b < 85:
        return 1
    if g > 140 and b < 100 and r < 110:
        return 2
    if r > 75 and b > 85 and g < 90:
        return 3
    return -1


def guard(im):
    x, y = im.width // 2, im.height // 2
    for delta in [-120, 120]:
        r, g, b = im.getpixel((x + delta, y))
        if not (abs(r - 38) < 25 and abs(g - 64) < 25 and abs(b - 115) < 25):
            return False
    return True


def receive(host):
    if not select.select([host.stdout], [], [], 3)[0]:
        raise TimeoutError("fixture timeout")
    return host.stdout.readline().strip()


def test(args, host):
    require(receive(host) == "ready")
    time.sleep(0.65)
    m = Mac(args)
    im = m.read()

    require(guard(im) and state(im) == 0)
    for i, fast in enumerate([False, True, True, False] * 3):
        start = time.monotonic()
        seq = GuardedActions(m.read, guard)
        if fast:
            seq.fill([key("right")], lambda v: state(v) == 0, lambda v: state(v) == 1)
            seq.submit(
                [key("down")],
                [key("left"), key("up")],
                lambda v: state(v) in (1, 2),
                lambda v: state(v) == 2,
                lambda v: state(v) == 0,
            )
        else:
            for j, k in enumerate(["right", "down", "left", "up"]):
                require(state(seq.exchange()) == j)
                seq.exchange([key(k)])
                time.sleep(0.18)
                require(state(seq.exchange()) == (j + 1) % 4)
            time.sleep(0.9)
            require(state(seq.exchange()) == 0)
        require(receive(host) == "receipt " + str(i + 1))
        print(
            json.dumps(
                {
                    "fast": fast,
                    "frames": seq.reads,
                    "writes": seq.writes,
                    "ms": round((time.monotonic() - start) * 1000),
                }
            ),
            flush=True,
        )
    m.f.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ip")
    parser.add_argument("pin")
    parser.add_argument("--user", required=True)
    parser.add_argument("--port", type=int, default=21118)
    args = parser.parse_args()
    with subprocess.Popen(
        [
            "ssh",
            "-T",
            "--",
            args.user + "@" + args.ip,
            "$HOME/.desktop-pilot/loop-fixture",
        ],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    ) as host:
        try:
            test(args, host)
        finally:
            host.stdin.close()
