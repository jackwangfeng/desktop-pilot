"""Run after Windows GNU release build with xvfb-run -a python3 tests/remote/windows_host.py."""

import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "scripts"))
from window_delta import Decoder


def test(p):
    def call(command):
        p.stdin.write(command + "\n")
        p.stdin.flush()
        line = p.stdout.readline()
        if not line:
            raise RuntimeError(f"DLL harness ended ({p.poll()})")
        return json.loads(line)

    for _ in range(40):
        entries = call("L")["windows"]
        panel = next((w for w in entries if w["title"] == "PilotTarget"), None)
        if panel:
            break
        time.sleep(0.1)
    assert panel, entries
    xid = panel["xid"]

    def send(f, **req):
        f.write(json.dumps(req).encode() + b"\n")
        return json.loads(f.readline())

    unavailable = 0
    for mode in ("S", "D"):
        info = call(f"{mode}{xid}")
        assert info["ok"], info
        uri = urlsplit(info["uri"])
        assert (
            uri.scheme == "pilot"
            and uri.hostname == "127.0.0.1"
            and len(uri.fragment) == 64
        )

        def connect(uri=uri):
            return socket.create_connection((uri.hostname, uri.port), timeout=20)

        for bad in ({}, {"token": "bad"}):
            with connect() as sock, sock.makefile("rwb", buffering=0) as f:
                assert send(f, op="live", **bad) == {
                    "ok": False,
                    "error": "unauthorized",
                }
        with connect() as sock, sock.makefile("rwb", buffering=0) as f:

            def request(op, uri=uri, **kwargs):
                return send(f, token=uri.fragment, op=op, **kwargs)

            menu = request("list_windows")
            assert menu["scope"] == ("single" if mode == "S" else "desktop"), menu
            assert menu["selected"] == xid
            assert request("select_window", xid=xid)["ok"]
            assert request("focus_window")["error"] == "read_only"
            frame = request("live", base=None)
            if frame.get("error") == "capture_failed":
                print(menu["scope"], "capture_failed; no frame accepted", flush=True)
                unavailable += 1
            else:
                assert frame["ok"], frame
                assert frame["window"]["xid"] == xid
                dec = Decoder()
                im = dec.apply(frame["video"])
                color = im.getpixel((im.width // 2, im.height // 2))
                print(
                    menu["scope"],
                    im.size,
                    color,
                    len(frame["controls"]),
                    "controls",
                    flush=True,
                )
                assert color == (30, 168, 140), color
                b = request("live", base=dec.seq)
                assert b["ok"] and dec.apply(b["video"]) == im
                assert (
                    request("invoke", id="x", frame=frame["frame"])["error"]
                    == "read_only"
                )
            assert request("invoke", id="x", frame="invalid")["error"] == "read_only"
            assert call("X")["ok"]
            try:
                assert f.read(1) == b""
            except ConnectionResetError:
                pass
        try:
            connect().close()
        except ConnectionRefusedError:
            pass
        else:
            raise AssertionError("revoked port remained open")

    # Explicit primary display sharing must neither require a selected HWND
    # nor publish the local UIA tree or write grants.
    desktop = call("P")
    assert desktop["ok"], desktop
    assert call("X")["ok"]
    result = call("M")
    assert result["ok"], result
    displays = result["monitors"]
    assert displays[0]["primary"] and displays[0]["origin"] == [0, 0]
    assert call("V18446744073709551615")["error"] == "display_changed"
    desktop = call(f"V{displays[0]['key']}")
    assert desktop["ok"], desktop
    uri = urlsplit(desktop["uri"])
    with connect(uri) as sock, sock.makefile("rwb", buffering=0) as f:
        first = send(f, op="live", token=uri.fragment, base=None)
        assert first.get("desktop") and not first.get("control"), first.get("error")
        assert first["controls"] == [] and "frame" not in first
        image = Decoder().apply(first["video"])
        print("primary display", image.size)
        # Keep the first stream open while other viewers enter and leave.
        # Each must receive a full baseline, even when the owner has a delta.
        for _ in range(4):
            with connect(uri) as peer, peer.makefile("rwb", buffering=0) as channel:
                fresh = send(channel, op="live", token=uri.fragment, base=None)
                assert fresh["video"]["kind"] == "full"
                assert not fresh.get("control")
                assert Decoder().apply(fresh["video"]).size == image.size
        follow = send(f, op="live", token=uri.fragment, base=first["video"]["seq"])
        assert follow["video"]["seq"] == first["video"]["seq"] + 1
        print("PASS independent desktop streams and reconnects")
        result = send(f, op="live", token=uri.fragment, base=follow["video"]["seq"],
                      input=[{"kind":"move", "x":0, "y":0}])
        assert result.get("error") == "read_only"
        assert call("X")["ok"]

    if unavailable:
        if os.environ.get("ALLOW_WINE_NO_PRINT") != "1":
            raise AssertionError("PrintWindow did not render the target window")
        print("SKIP pixel verification (Wine WM_PRINT unavailable)")


def main():
    with tempfile.TemporaryDirectory() as tmp:
        env = {
            **os.environ,
            "WINEPREFIX": os.environ.get("TEST_WINEPREFIX", tmp + "/wine"),
            "WINEARCH": "win64",
            "WINEDLLOVERRIDES": "mscoree,mshtml=",
            "WINEDEBUG": os.environ.get("WINEDEBUG", "-all"),
        }
        shutil.copy(
            root / "target/x86_64-pc-windows-gnu/release/pilot_windows.dll", tmp
        )
        subprocess.run(
            [
                "x86_64-w64-mingw32-gcc",
                str(root / "tests/remote/windows_host.c"),
                "-lgdi32",
                "-o",
                "probe.exe",
            ],
            check=True,
            cwd=tmp,
        )
        with subprocess.Popen(
            ["wine", "probe.exe"],
            cwd=tmp,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        ) as p:
            try:
                test(p)
            finally:
                p.stdin.close()
                p.wait(timeout=10)
                subprocess.run(["wineserver", "-w"], env=env, timeout=20, check=True)
        assert p.returncode == 0
    print("PASS list, start, select, auth, read-only, stop and revocation")


if __name__ == "__main__":
    main()
