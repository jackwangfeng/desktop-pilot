"""Rerun both saved draws with the new DesktopPilot binary, without Drive."""

import json
import os
import subprocess as sp
import sys
from pathlib import Path

from mac_blind import BIN, trial


def main(port, model, fixture, out):
    out = Path(out).resolve()
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    with sp.Popen(
        [BIN / "pilot-resident", model, "coder390", "--write"],
        env=env,
        stdin=sp.PIPE,
        stdout=sp.PIPE,
        text=True,
    ) as proc:
        try:
            for name in ("first", "cases"):
                folder = out / name
                folder.mkdir()
                manifest = json.loads(
                    (out.parent / "blind" / (name + ".json")).read_text()
                )
                (folder / "cases.json").write_text(json.dumps(manifest, indent=2))
                for i in [5, 4, 0, 1, 2, 3]:
                    trial(
                        proc, port, Path(fixture).resolve(), folder, manifest, i, "dp"
                    )
        finally:
            proc.stdin.close()


if __name__ == "__main__":
    main(*sys.argv[1:])
