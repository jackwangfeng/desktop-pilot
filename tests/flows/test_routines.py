"""Regression checks for false completion, missing plans and model fallback."""

import json
import tempfile
import unittest
from pathlib import Path

from score_routines import score


class RoutineScore(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "runs").mkdir()
        (self.root / "routine.json").write_text(
            json.dumps({"target": "FixtureApp", "steps": [{"action": "press"}]})
        )
        self.log(True)
        self.write(0, 1)
        self.write(1, 0)

    def log(self, verified):
        (self.root / "log").write_text(
            "\n".join(
                json.dumps(
                    {
                        "session": str(i),
                        "trial": i,
                        "verified": verified,
                        "app_ms": 23 if verified else None,
                    }
                )
                for i in range(2)
            )
        )

    def write(self, i, turns):
        messages = [
            {"type": "task_start", "t": 1.0},
            {
                "type": "run_done",
                "t": 1.1,
                "turns": turns,
                "commands": 1,
                "status": "done",
                "summary": "Routine finished",
            },
        ]
        if turns:
            messages.insert(1, {"type": "turn"})
        (self.root / "runs" / f"{i}.jsonl").write_text(
            "\n".join(map(json.dumps, messages))
        )

    def outcomes(self):
        return [r["outcome"] for r in score(self.root)]

    def test_verified(self):
        self.assertEqual(self.outcomes(), ["learned", "replayed"])

    def test_false_done(self):
        self.log(False)
        self.assertEqual(self.outcomes(), ["failed", "failed"])

    def test_fallback(self):
        self.write(1, 1)
        self.assertEqual(self.outcomes(), ["learned", "replanned"])

    def test_no_plan(self):
        (self.root / "routine.json").unlink()
        (self.root / "runs" / "1.jsonl").write_text("")
        self.assertEqual(self.outcomes(), ["not_saved"])


class MacFixture(unittest.TestCase):
    def test_reject_unchanged_layout(self):
        from mac_routines import validate_positions

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "event"
            positions = path.with_suffix(".positions")
            positions.write_text("[[155,275],[155,210]]")
            validate_positions(path, 1)
            with self.assertRaises(ValueError):
                validate_positions(path, 2)
            positions.write_text("[[215,275],[215,210]]")
            with self.assertRaises(ValueError):
                validate_positions(path, 2)
            positions.write_text("[[215,210],[215,275]]")
            validate_positions(path, 2)

    def test_partial_steps(self):
        from mac_routines import check_events

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "event"
            path.write_text("2 Search Hazel\n3 Details Hazel\n4 Preview Hazel\n")
            self.assertEqual(check_events(path, "Steps", 1), (False, None))
            path.write_text(path.read_text() + "5 Finish Hazel\n")
            self.assertEqual(check_events(path, "Steps", 1), (True, 4000))


class MacPair(unittest.TestCase):
    def test_missing_sample_rejected(self):
        from score_mac_pair import collect

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            ff = root / "freefall.csv"
            ff.write_text(
                "kind,trial,variant,outcome,app_ms,turns\nSingle,0,learn,learned,1000,2\n"
            )
            dp = root / "dp.jsonl"
            dp.write_text("")
            with self.assertRaisesRegex(ValueError, "missing replay"):
                collect(ff, dp)
