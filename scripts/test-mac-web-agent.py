"""Offline integration test for the macOS web target. Run with the pilot-agent path."""

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

if not __debug__:
    raise SystemExit("Run with assertions enabled")
agent = Path(sys.argv[1]).resolve()
cli = agent.with_name("pilot-cli")
with tempfile.TemporaryDirectory() as tmp, ExitStack() as cleanup:
    root = Path(tmp)
    model = root / "model.json"
    task = root / "task.json"
    values = root / "values.json"
    page = root / "form.html"
    prior_key = None
    source = None
    chrome = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        f"--user-data-dir={root}/profile",
        "--no-first-run",
        "--force-renderer-accessibility",
        "--no-default-browser-check",
        "--disable-background-networking",
    ]
    for index, value in enumerate(
        [
            "Rome",
            "Oslo",
            "Lima",
            "York",
            "Kyoto",
            "Bern",
            "Dublin",
            "Prague",
            "Vienna",
            "Cairo",
        ]
    ):
        field = "Destination" if index >= 4 else "City"
        if index >= 6:
            field = "城市" if index != 9 else "Billing City"
        if 2 <= index <= 4 or index in (6, 8, 9):
            page = root / f"other{index}.html"
        navigate = (
            "apply.addEventListener('click',()=>location.hash='done');"
            if index == 3
            else ""
        )
        title = f"Pilot Offline Form {time.time_ns()}"
        page.write_text(
            f"""<!doctype html><meta charset="utf-8"><title>{title}</title>
            <h1>Workspace</h1><div style="height:{(index % 5) * 90}px"></div>
            <input id="city" aria-label="{field}"><button id="apply">Apply</button>
            <p id="receipt">Waiting</p>
            <script>let n=0, edited=false; city.oninput=()=>edited=true;
            apply.onclick=()=>receipt.textContent=++n===1 && edited &&
            city.value==="{value}"?"Completed":"Wrong";{navigate}</script>""",
            encoding="utf-8",
        )
        if index == 0:

            def close_fixture():
                processes = subprocess.check_output(
                    ["ps", "-axww", "-o", "pid=,command="], text=True
                )
                for row in processes.splitlines():
                    pid, _, command = row.strip().partition(" ")
                    if (
                        command.startswith(chrome[0] + " ")
                        and chrome[1] in command.split()
                    ):
                        os.kill(int(pid), signal.SIGTERM)
                        time.sleep(1)

            cleanup.callback(close_fixture)
            subprocess.run(
                [
                    "open",
                    "-n",
                    "-a",
                    "Google Chrome",
                    "--args",
                    *chrome[1:],
                    page.as_uri(),
                ],
                check=True,
            )
            time.sleep(2)
        else:
            subprocess.run(
                [*chrome, page.as_uri()], check=True, timeout=10, capture_output=True
            )
        time.sleep(1.8)
        windows = json.loads(
            subprocess.check_output([cli, "--app", "list_windows"], timeout=15)
        )
        window = windows["windows"][0]
        assert window["app"] == "Google Chrome" and title in window["title"], (
            "not foreground"
        )
        task.write_text(
            json.dumps(
                {
                    "goal": (
                        f"请把{field}填为{value}，然后点击Apply。"
                        if index in (1, 5, 7)
                        else f"Fill {field} with {value} then Apply"
                    ),
                    "allow": {"set_text": [field], "invoke": ["Apply"]},
                    "expect": {"name": "Completed", "role": "label"},
                }
            )
        )
        values.write_text(json.dumps({field: value}))
        if index in (0, 3):
            model.write_text(
                json.dumps(
                    {
                        "provider": "replay",
                        "actions": [
                            {"op": "set_text", "name": "City", "value": value},
                            {"op": "invoke", "name": "Apply"},
                        ],
                    }
                )
            )
        elif index in (1, 4):
            model.unlink()  # A catalog miss cannot use the first plan again.
        inspected = json.loads(
            subprocess.run(
                [agent, "--inspect-window", str(window["xid"])],
                timeout=20,
                check=False,
                capture_output=True,
            ).stdout
        )
        assert inspected.get("scope") == "web", inspected
        args = [
            agent,
            task,
            model,
            "--skills",
            root / "skills",
            values,
            "--anchor",
            "label",
            "Workspace",
            "--write",
            "--target-key",
            inspected["target_key"],
            "--web-window" if index == 1 else "--auto-window",
            str(window["xid"]),
        ]
        if index == 2:
            wrong = args.copy()
            wrong[-3] = prior_key
            rejected = subprocess.run(
                wrong, check=False, capture_output=True, timeout=25
            )
            assert json.loads(rejected.stdout)["error"] == "target_changed"
        if index == 4:
            assert source is not None
            mapping = root / "map.json"
            mapping.write_text(json.dumps([["Wrong", field]]))
            args[6:6] = [
                "--transfer-form",
                source,
                mapping,
                "--request-id",
                "transfer01",
            ]
            bad = subprocess.run(args, check=False, capture_output=True, timeout=25)
            assert json.loads(bad.stdout)["error"] == "invalid_transfer", bad.stdout
            mapping.write_text(json.dumps([["City", field]]))
        if index >= 6:
            assert not model.exists()
            args[6:6] = ["--auto-transfer", "--request-id", f"auto-transfer-{index}"]
        prior_key = inspected["target_key"]
        result = subprocess.run(args, check=False, capture_output=True, timeout=25)
        report = json.loads(result.stdout)
        print(
            index,
            report.get("skill_mode"),
            report.get("error"),
            report.get("elapsed_ms"),
        )
        if index in (8, 9):
            assert report["error"] == (
                "ambiguous_transfer" if index == 8 else "no_matching_form"
            ), report
            assert not report.get("write_started"), report
            continue
        if index == 6:
            assert report["skill_mode"] == "transfer" and report["skill_saved"], report
            assert report["automatic_transfer"] and report["requests"] == 0
            continue
        if index == 2:
            assert report["error"] == "config_unavailable", report
            continue
        if index == 3:
            assert report["error"] == "outcome_unknown" and report["write_started"], (
                report
            )
            assert report["cause"] == "window_changed"
            continue
        assert result.returncode == 0 and report["ok"]
        if index == 0:
            (source,) = (root / "skills").glob("*.json")
        if index == 4:
            assert report["skill_mode"] == "transfer" and report["skill_saved"]
            assert report["requests"] == 0
            duplicate = subprocess.run(
                args, check=False, capture_output=True, timeout=25
            )
            assert json.loads(duplicate.stdout)["error"] == "duplicate_request"
            continue
        assert report["skill_mode"] == ("replay" if index else "learn")
        assert report["capabilities"]["scope"] == "web"
        assert report["skill_match"] == "form"
        if index in (1, 5, 7):
            assert report["requests"] == 0
        if index == 7:
            args[8] = "new-request-after-replay"
        # A pre-existing receipt must block any new submission.
        retry = subprocess.run(args, check=False, capture_output=True, timeout=25)
        assert (
            retry.returncode
            and json.loads(retry.stdout)["error"] == "already_satisfied"
        )
    print("PASS")
