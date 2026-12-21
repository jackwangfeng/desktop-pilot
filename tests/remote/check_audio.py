"""Read a desktop test invitation on stdin. Check a known 440 Hz test signal without recording it."""
import array
import base64
import hashlib
import json
import math
import socket
import ssl
import sys
import time
from urllib.parse import urlsplit


def check(invitation, connect_host=None):
    url = urlsplit(invitation.strip())
    assert url.scheme == "pilot+tls"
    fingerprint, token = url.fragment.split(".")
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.set_alpn_protocols(["pilot-hd1"])
    with socket.create_connection((connect_host or url.hostname, url.port), timeout=10) as sock:
        with ctx.wrap_socket(sock, server_hostname=url.hostname) as tls, tls.makefile("rwb") as stream:
            if hashlib.sha256(tls.getpeercert(True)).hexdigest() != fingerprint:
                raise ValueError("unexpected certificate")
            seq = None
            samples = crossings = energy = 0
            previous = 0
            limit = time.monotonic() + 8
            while samples < 48000 and time.monotonic() < limit:
                stream.write(json.dumps(dict(op="live", base=seq, token=token)).encode() + b"\n")
                stream.flush()
                result = json.loads(stream.readline(32 * 1024**2))
                assert result.get("desktop") and result.get("ok") and "audio" in result
                seq = result["video"]["seq"]
                data = base64.b64decode(result["audio"], validate=True)
                assert len(data) <= 5760
                pcm = array.array("h", data)
                if sys.byteorder == "big":
                    pcm.byteswap()
                for value in pcm:
                    crossings += previous < 0 <= value
                    energy += value * value
                    previous = value
                samples += len(pcm)
                time.sleep(0.015)
    assert samples >= 48000, "insufficient audio"
    frequency = 24000 * crossings / samples
    rms = math.sqrt(energy / samples)
    print(f"{samples} samples, {frequency:.1f} Hz, RMS {rms:.1f}")
    assert rms > 50 and abs(frequency - 440) < 8, "unexpected audio"


if __name__ == "__main__":
    check(sys.stdin.readline())
