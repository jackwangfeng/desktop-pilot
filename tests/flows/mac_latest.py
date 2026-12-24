"""Paired Mac bench with a source-built CLI and an independently foregrounded app."""

import json
import os
import subprocess as sp
import sys
from pathlib import Path

from mac_blind import BIN, trial


def main(port, model, fixture, out, client, mode):
    out = Path(out).resolve()
    manifest = json.loads((out / "cases.json").read_text())
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    background = mode == "background"
    if mode not in ("drive", "background") or not Path(client).is_file():
        raise ValueError("missing native client or mode")
    args = [BIN / "pilot-resident", model, "coder390", "--write"]
    if background:
        args.append("--background")
    with sp.Popen(args, env=env, stdin=sp.PIPE, stdout=sp.PIPE, text=True) as proc:
        try:
            for i, case in enumerate(manifest["cases"]):
                for engine in [case["first"], "ff" if case["first"] == "dp" else "dp"]:
                    trial(
                        proc,
                        port,
                        Path(fixture).resolve(),
                        out,
                        manifest,
                        i,
                        engine,
                        client=client,
                        background=background,
                    )
        finally:
            proc.stdin.close()


if __name__ == "__main__":
    main(*sys.argv[1:])
