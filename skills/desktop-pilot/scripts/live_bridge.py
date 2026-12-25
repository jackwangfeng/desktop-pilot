"""One task, one private visual context on the configured BW worker."""
from contextlib import contextmanager
from pathlib import Path
import secrets
import select
import shlex
import socket
import subprocess

# Keep stdin open as the lifetime signal. The GPU child does not read it.
REMOTE = r"""
import os, pathlib, select, subprocess, sys, tempfile, time
os.umask(0o077)
root = pathlib.Path.home() / 'desktop-pilot-live'
python = root / 'mini-venv/bin/python'
if not python.is_file():
    sys.exit("Missing DesktopPilot MiniCPM environment")
free = subprocess.check_output(['nvidia-smi','-i','0','--query-gpu=memory.free','--format=csv,noheader,nounits'])
if int(free) < 23552:
    sys.exit("Insufficient free VRAM on BW GPU 0")
size = int(sys.stdin.buffer.readline())
assert 0 < size < 1048576
source = sys.stdin.buffer.read(size)
assert len(source) == size
where = pathlib.Path(sys.argv[1])
where.mkdir(mode=0o700)
try:
    (where/'worker.py').write_bytes(source)
    with (where/'log').open('wb') as out:
        proc = subprocess.Popen([python,'-u','worker.py','miniact'], cwd=where,
            stdin=subprocess.DEVNULL,stdout=out,stderr=out,
            env=dict(os.environ,CUDA_VISIBLE_DEVICES='0',HF_HUB_OFFLINE='1',OMP_NUM_THREADS='4'))
        try:
            until = time.monotonic()+90
            while not (where/'miniact.sock').is_socket():
                if proc.poll() is not None or time.monotonic() > until:
                    sys.exit("BW LiveVision failed to start")
                if select.select([sys.stdin],[],[],0.2)[0]:
                    sys.exit()
            print("ready",flush=True)
            select.select([sys.stdin],[],[],360)
        finally:
            if proc.poll() is None:
                proc.terminate()
                try: proc.wait(8)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
finally:
    for name in ('worker.py','log','miniact.sock'):
        (where/name).unlink(missing_ok=True)
    where.rmdir()
"""


@contextmanager
def bw_worker():
    """Forward the private socket over a dedicated SSH connection, never a public listener."""
    local = Path(__file__).resolve()
    source = local.with_name("vision_worker.py")
    if not source.exists():
        source = local.parents[3] / "scripts/vision/worker.py"
    payload = source.read_bytes()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    remote = "/tmp/dp-live-" + secrets.token_hex(16)
    command = ["ssh", "-T", "-o", "ControlPath=none", "-o", "BatchMode=yes",
               "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=8",
               "-o", "ExitOnForwardFailure=yes", "-L", f"127.0.0.1:{port}:{remote}/miniact.sock",
               "bw", "python3 -c " + shlex.quote(REMOTE) + " " + remote]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            proc.stdin.write(str(len(payload)).encode() + b"\n" + payload)
            proc.stdin.flush()
            if not select.select([proc.stdout], [], [], 105)[0] or proc.stdout.readline() != b"ready\n":
                raise RuntimeError("No live worker available. Task was not started.")
            yield port
        finally:
            proc.stdin.close()
            try:
                proc.wait(12)
            except subprocess.TimeoutExpired:
                proc.kill()
