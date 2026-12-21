"""Real Linux FFI host and native Dart viewer. Pass --relay to use the public relay."""

import argparse
import os
import ctypes as c
import json
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import threading
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--relay", action="store_true")
    parser.add_argument("--desktop", choices=["temporary", "fixed"], help="Test app login using a temporary settings directory")
    parser.add_argument("--bind", help="Assigned private IPv4 address")
    args = parser.parse_args()
    lib = c.CDLL("target/release/libpilot_core.so")
    ptr = c.c_void_p
    for name, result, params in [
        ("dp_settings",ptr,[c.c_int,ptr,c.c_size_t]),
        ("dp_direct_start_configured",ptr,[c.c_char_p,c.c_char_p]),
        ("dp_direct_start", ptr, [c.c_char_p, c.c_char_p]),
        ("dp_direct_addresses", ptr, []),
        ("dp_direct_access", ptr, [ptr, c.c_uint32]),
        ("dp_direct_relay_status", c.c_int32, [ptr]),
        ("dp_direct_stop", None, [ptr]),
        ("dp_release", None, [ptr]),
    ]:
        fn = getattr(lib, name)
        fn.argtypes = params
        fn.restype = result

    def read(p):
        if not p:
            raise RuntimeError("FFI failed")
        try:
            return json.loads(c.string_at(p))
        finally:
            lib.dp_release(p)

    bind = args.bind or read(lib.dp_direct_addresses())[0]
    with tempfile.TemporaryDirectory() as folder, socket.socket(
        socket.AF_UNIX
    ) as server:
        path = str(Path(folder) / "source.sock")
        server.bind(path)
        server.listen(1)
        server.settimeout(45)
        seq = 1 + secrets.randbelow(1000000)
        received = threading.Event()

        def source():
            with server.accept()[0] as channel:
                channel.settimeout(5)
                with channel.makefile("rb") as file:
                    request = json.loads(file.readline(512))
                if request != {"op": "live", "base": None}:
                    return
                reply = {
                    "ok": True,
                    "frame": "local-only",
                    "video": {
                        "kind": "full",
                        "size": [1, 1],
                        "blocks": [],
                        "seq": seq,
                    },
                }
                channel.sendall(json.dumps(reply).encode() + b"\n")
                received.set()

        fixed = None
        if args.desktop:
            old_home = os.environ.get("HOME")
            os.environ["HOME"] = folder
            try:
                if args.desktop == "fixed":
                    fixed = "MiXeD " + secrets.token_hex(16)
                    req = json.dumps({"op": "save", "port": 21118, "password":fixed}).encode()
                    buf = lib.dp_settings(0,None,len(req))
                    assert buf
                    c.memmove(buf,req,len(req))
                    result = lib.dp_settings(1,buf,len(req))
                    assert result
                    try:
                        assert json.loads(c.string_at(result))["fixed"]
                    finally:
                        lib.dp_settings(2,result,0)
                    assert fixed not in (Path(folder)/".desktop-pilot/sharing.json").read_text()
                handle = lib.dp_direct_start_configured(path.encode(),bind.encode())
            finally:
                if old_home is None:
                    del os.environ["HOME"]
                else:
                    os.environ["HOME"] = old_home
        else:
            handle = lib.dp_direct_start(path.encode(), bind.encode())
        if not handle:
            raise RuntimeError("host startup failed")
        try:
            device = 100000000 + secrets.randbelow(900000000) if args.relay else 0
            details = read(lib.dp_direct_access(handle, device))
            if not details["ok"]:
                raise RuntimeError("access failed")
            if args.desktop:
                assert details["address"] == f"{bind}:21118"
                assert details["fixed"] == bool(fixed)
            if device:
                until = time.monotonic() + 15
                while lib.dp_direct_relay_status(handle) != 2:
                    if time.monotonic() >= until:
                        raise RuntimeError("relay registration timeout")
                    time.sleep(0.05)
            threading.Thread(target=source, daemon=True).start()
            data = {
                "seq": seq,
                "target": str(device) if device else (bind if args.desktop else details["address"]),
                "password": fixed or details["password"],
                "fingerprint": details["fingerprint"],
            }
            subprocess.run(
                ["dart", "tool/relay_probe.dart"],
                cwd="viewer",
                text=True,
                check=True,
                input=json.dumps(data),
                timeout=40,
            )
            if not received.wait(1):
                raise RuntimeError("fixture was not reached")
            if args.desktop:
                status = read(lib.dp_direct_access(handle,0xffffffff))
                assert status["password"] is None
                assert (status["remaining"] > 0) == bool(fixed)
            print("Relay OK" if device else "LAN OK")
        finally:
            lib.dp_direct_stop(handle)


if __name__ == "__main__":
    main()
