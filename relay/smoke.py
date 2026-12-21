"""Exercise a deployed relay with two simulated peers and synthetic data only."""
import secrets
import socket
import sys
import time

target = (sys.argv[1],80)
room = str(secrets.randbelow(900000000) + 100000000).encode()


def read(sock, n):
    out = bytearray()
    while len(out) < n:
        data = sock.recv(n-len(out))
        if not data:
            raise EOFError
        out.extend(data)
    return bytes(out)


def peer(role, expected):
    s = socket.create_connection(target, 6)
    s.sendall(b"GET /dp1 HTTP/1.1\r\nHost: dp-relay.zzss.fun\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n")
    headers = b""
    while not headers.endswith(b"\r\n\r\n"):
        headers += read(s,1)
        assert len(headers) <= 4096
    assert headers.startswith(b"HTTP/1.1 101 "), headers[:48]
    s.sendall(b"DP1 " + role + b" " + room + b"\n")
    assert read(s,len(expected)) == expected
    return s


with peer(b"HOST",b"READY\n") as host:
    peer(b"HOST",b"ERR\n").close()
    with peer(b"JOIN",b"OK\n") as viewer:
        assert read(host,3) == b"OK\n"
        for src,dst in [(host,viewer),(viewer,host)]:
            data = secrets.token_bytes(65536)
            src.sendall(data)
            assert read(dst,len(data)) == data
    assert not host.recv(1)
time.sleep(.4)
peer(b"HOST",b"READY\n").close()
print("Pair, duplicate rejection, 64KiB each way, disconnect and re-registration passed.")
