"""Exercise --auto-window with a disposable native AppKit fixture, no model."""

import json
import os
import plistlib
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

if not __debug__:
    raise SystemExit("Run with assertions enabled")
agent = Path(sys.argv[1]).resolve()
cli = agent.with_name("pilot-cli")
fixture = Path(__file__).resolve().parents[1] / "tests/flows/Fixture.swift"
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    bundle = root / "FixtureApp.app"
    exe = bundle / "Contents/MacOS/FixtureApp"
    exe.parent.mkdir(parents=True)
    (bundle / "Contents/Info.plist").write_bytes(
        plistlib.dumps(
            {
                "CFBundleExecutable": "FixtureApp",
                "CFBundleIdentifier": "com.desktop.pilot.routefixture",
                "CFBundleName": "FixtureApp",
                "CFBundlePackageType": "APPL",
            }
        )
    )
    subprocess.run(["swiftc", fixture, "-o", exe], check=True)
    subprocess.run(["codesign", "--force", "-s", "-", bundle], check=True)
    events = root / "events"
    subprocess.run(
        [
            "open",
            "-n",
            "--env",
            "FLOW_KIND=Form",
            "--env",
            f"FLOW_LOG={events}",
            bundle,
        ],
        check=True,
    )
    time.sleep(1.8)
    windows = json.loads(
        subprocess.check_output([cli, "--app", "list_windows"], timeout=15)
    )["windows"]

    def owns(pid):
        row = subprocess.run(
            ["ps", "-ww", "-p", str(pid), "-o", "comm="],
            check=False,
            capture_output=True,
            text=True,
        )
        return (
            row.returncode == 0 and Path(row.stdout.strip()).resolve() == exe.resolve()
        )

    (window,) = [w for w in windows if w["title"] == "FixtureApp" and owns(w["pid"])]
    try:
        assert window == windows[0]
        xid = str(window["xid"])
        identity = json.loads(
            subprocess.check_output([agent, "--inspect-window", xid], timeout=20)
        )
        assert identity["scope"] == "application"
        task = root / "task.json"
        model = root / "plan.json"
        task.write_text(
            json.dumps(
                {
                    "goal": "Rome and Hazel then Apply",
                    "allow": {"set_text": ["City", "Team"], "invoke": ["Apply"]},
                    "expect": {"name": "Completed", "role": "label"},
                }
            )
        )
        model.write_text(
            json.dumps(
                {
                    "provider": "replay",
                    "actions": [
                        {"op": "set_text", "name": "City", "value": "Rome"},
                        {"op": "set_text", "name": "Team", "value": "Hazel"},
                        {"op": "invoke", "name": "Apply"},
                    ],
                }
            )
        )
        args = [agent, task, model, "--write", "--target-key", identity["target_key"]]
        refused = subprocess.run(
            [*args, "--web-window", xid], check=False, capture_output=True, timeout=20
        )
        assert refused.returncode and not events.exists()
        result = json.loads(
            subprocess.check_output([*args, "--auto-window", xid], timeout=25)
        )
        assert result["ok"] and result["capabilities"]["scope"] == "application"
        assert events.read_text().split()[1:] == ["Apply", "Rome|Hazel"]
        print("PASS", result["elapsed_ms"])
    finally:
        if owns(window["pid"]):
            os.kill(window["pid"], signal.SIGTERM)
