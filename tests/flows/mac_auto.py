"""Learn, restart offline, then send the same auto operation with changed data."""

import json
import os
import subprocess as sp
import sys
from pathlib import Path

from mac_blind import BIN, trial


def main(port, model, fixture, out):
    out = Path(out).resolve()
    env = {k: v for k, v in os.environ.items() if not k.startswith("PILOT_")}
    skills = out / "library"
    skills.mkdir(mode=0o700)
    for phase in ("learn", "replay"):
        folder = out / phase
        folder.mkdir()
        manifest = json.loads((out / "cases.json").read_text())
        if phase == "replay":
            for group in manifest["allow"].values():
                group.reverse()
            for case in manifest["cases"]:
                case["shift"] ^= 1
                for key, value in zip(case["values"], ["Peach", "Pecan", "Panda"]):
                    case["goal"] = case["goal"].replace(case["values"][key], value)
                    case["values"][key] = value
        (folder / "cases.json").write_text(json.dumps(manifest, indent=2))
        with sp.Popen(
            [
                BIN / "pilot-resident",
                model if phase == "learn" else "0",
                "coder390",
                "--write",
                "--skills",
                skills,
            ],
            env=env,
            stdin=sp.PIPE,
            stdout=sp.PIPE,
            text=True,
        ) as proc:
            try:
                for i in [4, 5, 0, 1, 2, 3]:
                    trial(
                        proc, port, Path(fixture).resolve(), folder, manifest, i, "auto"
                    )
                    r = json.loads((folder / f"{i}-auto").read_text())
                    if not (
                        r.get("ok")
                        and r.get("skill_mode") == phase
                        and r.get("skill_revision") == 1
                        and (
                            r.get("skill_saved")
                            if phase == "learn"
                            else r["requests"] == 0
                        )
                    ):
                        raise RuntimeError(r)
            finally:
                proc.stdin.close()


if __name__ == "__main__":
    main(*sys.argv[1:])
