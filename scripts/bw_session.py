import asyncio
import base64
from contextlib import asynccontextmanager
from pathlib import Path


def payload(live):
    root = Path(__file__).resolve().parents[1]
    bridge = (root / "src/bw_bridge.py").read_bytes()
    if not live:
        return bridge
    # Ship version-matched modules without writing to the model host.
    codec = (root / "scripts/video_codec.py").read_bytes()
    server = (root / "scripts/bw_live_server.py").read_bytes()
    return (
        b"import types,sys\n"
        + b"def load(name,source):\n m=types.ModuleType(name);sys.modules[name]=m;exec(source,m.__dict__)\n"
        + b"load('bw_bridge',"
        + repr(bridge).encode()
        + b")\n"
        + b"load('video_codec',"
        + repr(codec).encode()
        + b")\n"
        + server
    )


def ssh_args(live):
    source = base64.b64encode(payload(live)).decode()
    remote = f"""python3 -u -c 'import base64;exec(base64.b64decode("{source}"))'"""
    return (
        "ssh",
        "-T",
        "-oBatchMode=yes",
        "-oConnectTimeout=5",
        "bw",
        remote,
    )


@asynccontextmanager
async def connection(live=False):
    proc = await asyncio.create_subprocess_exec(
        *ssh_args(live),
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        yield proc
    finally:
        proc.stdin.close()
        if live:
            try:
                await asyncio.wait_for(proc.wait(), 3)
            except TimeoutError:
                pass
        if proc.returncode is None:
            proc.kill()
        await proc.wait()


if __name__ == "__main__":
    import os

    os.execvp("ssh", ssh_args(True))
