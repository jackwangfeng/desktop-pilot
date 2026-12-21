"""Integration check for a direct invitation (test windows only). Read it from stdin."""
import hashlib
import json
import socket
import ssl
import sys
import time
from urllib.parse import urlsplit

from window_delta import Decoder


def main():
    url = urlsplit(sys.stdin.readline().strip())
    assert url.scheme == "pilot+tls"
    pin, token = url.fragment.split(".")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    # This is an ephemeral test certificate, pinned before sending any request.
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE

    def connect():
        raw = socket.create_connection((url.hostname, url.port), timeout=7)
        tls = context.wrap_socket(raw, server_hostname=url.hostname)
        assert hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest() == pin
        return tls

    def call(stream, op="live", base=None, key=token):
        request = dict(op=op, base=base, token=key)
        stream.write(json.dumps(request).encode() + b"\n")
        stream.flush()
        return json.loads(stream.readline(32 * 1024**2))

    for options, error in [({"key": "wrong"}, "unauthorized"), ({"op": "invoke"}, "bad_request")]:
        with connect() as s, s.makefile("rwb") as f:
            assert call(f, **options)["error"] == error
    for _ in range(2):
        dec = Decoder()
        with connect() as s, s.makefile("rwb") as f:
            packet = call(f)
            assert packet["ok"] and "frame" not in packet
            assert all(c is None for c in packet["controls"])
            assert packet["window"]["xid"] == 0
            first = dec.apply(packet["video"])
            with connect() as other, other.makefile("rwb") as g:
                assert call(g)["error"] == "busy"
            second = dec.apply(call(f, base=dec.seq)["video"])
            assert first.size == second.size
            print("Direct OK", second.size, dec.seq)
        time.sleep(.2)


if __name__ == "__main__":
    main()
