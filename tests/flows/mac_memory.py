"""Compare cross-session reuse. One private persistent history per task kind."""
import sys
import tempfile
from pathlib import Path

from mac_adaptive import execute as adaptive
from mac_mini_model import execute as mini
from mac_skills import run

if __name__ == "__main__":
    root = Path(tempfile.mkdtemp(dir=".", prefix="memory-")).resolve()
    print(root, flush=True)
    fixture = Path("mini71742/FixtureApp.app").resolve()
    for index, kind in enumerate(sys.argv[2:] or ["Single", "Form", "Triple", "Wizard"]):
        for name in ["memory", "adaptive"]:
            (root / kind / name).mkdir(parents=True)
        learned = False
        for trial in range(3):
            modes = ["memory", "adaptive"]
            if (index + trial) % 2:
                modes.reverse()
            for name in modes:
                if name == "adaptive" and trial and not learned:
                    continue
                phase = "memory" if name == "memory" else ("replay" if trial else "learn")
                ok = run(kind, phase, root / kind / name, trial, int(sys.argv[1]), fixture,
                         executor=mini if name == "memory" else adaptive)
                if name == "adaptive" and not trial:
                    learned = ok
