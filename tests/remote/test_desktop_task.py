"""Exercise the launcher without a desktop, network or credentials."""
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "skills/desktop-pilot/scripts"))
import desktop_task as task
sys.path.pop(0)


class TaskLauncher(unittest.TestCase):
    def test_only_one_tool_receipt(self):
        summary = json.dumps(dict(type="item.completed", item=dict(type="agent_message", text="verified")))
        result = dict(ok=True, verified=True)
        event = json.dumps(dict(type="item.completed", item=dict(
            type="mcp_tool_call", server="desktop_pilot", tool="desktop_run_task",
            result=dict(structuredContent=result))))
        self.assertEqual(task.tool_report(event + "\n" + summary), result)
        for output in (summary, event + "\n" + event, event.replace("desktop_run_task", "other")):
            with self.assertRaises(ValueError):
                task.tool_report(output)

    def test_scope_required_before_launch(self):
        base = ["dp", "--auto", "--write", "--request-id", "example-001", "--login-file", "/unused"]
        for extra in (["--anchor", "Lab"], ["--expect-label", "Done"],
                      ["--anchor", "Lab", "--expect-label", "Done", "--live-bw"]):
            with patch.object(sys, "argv", base + extra), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as error:
                    task.main()
                self.assertEqual(error.exception.code, 2)

    def test_auto_private_profile_and_forwarding(self):
        argv = ["dp", "--auto", "--write", "--request-id", "example-001", "--login-file", "/unused",
                "--via", "cam165", "--anchor", "Lab", "--expect-label", "Done", "--key", "right",
                "--region", "1", "2", "300", "400", "--live-port", "12345"]
        def check(cmd, input):
            self.assertEqual(cmd[1:3], ["--via", "cam165"])
            self.assertEqual(json.loads(input), {"goal": "test goal"})
            self.profile = Path(cmd[cmd.index("--desktop-task") + 1])
            self.assertEqual(self.profile.stat().st_mode & 0o777, 0o600)
            profile = json.loads(self.profile.read_bytes())
            self.assertNotIn("actions", profile)
            self.assertEqual(profile["hybrid"]["keys"], ["right"])
            self.assertEqual(profile["hybrid"]["live_port"], 12345)
            return task.subprocess.CompletedProcess(cmd, 0)

        with tempfile.TemporaryDirectory() as home, patch.object(Path, "home", return_value=Path(home)), \
                patch.object(sys, "argv", argv), patch.object(sys, "stdin", io.StringIO("test goal\n")), \
                patch.object(task, "locate", return_value={"cli": "cli"}), \
                patch.object(task.subprocess, "run", side_effect=check):
            self.assertEqual(task.main(), 0)
            self.assertFalse(self.profile.exists())


if __name__ == "__main__":
    unittest.main()
