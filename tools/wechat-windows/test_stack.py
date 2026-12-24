"""No remote connection, model or desktop access."""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


class TestStack(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        old = os.getcwd()
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(os.chdir, old)
        os.chdir(self.tmp.name)
        Path("windows.json").write_text(
            json.dumps({str(i): [91, 200 + i, 598, 476, 302] for i in range(1, 7)})
        )
        for name in ("stack", "layout", "frames"):
            sys.modules.pop(name, None)
        import stack

        self.stack = stack
        self.wins = {
            k: {
                "pid": p,
                "id": i,
                "width": w,
                "height": h,
                "x": 55,
                "y": 55,
                "tab": True,
                "clear": False,
            }
            for k, (p, i, w, h, _) in stack.rooms.items()
        }
        self.sig = {str(w["id"]): 1 for w in self.wins.values()}

    def test_binding(self):
        self.assertEqual(
            self.stack.bind({"windows": list(self.wins.values())}), self.wins
        )
        for key in ("pid", "id", "height", "width"):
            self.assertFalse(
                self.stack.bind(
                    {"windows": [dict(w, **{key: 0}) for w in self.wins.values()]}
                )
            )

    def test_idle_change_fallback(self):
        s = self.stack.Scheduler()
        for n in range(len(self.wins)):
            g = s.choose(self.wins, self.sig, n * 0.3)
            self.assertIsNotNone(g)
            s.observed(g, self.wins[g], self.sig, n * 0.3, False)
        self.assertIsNone(s.choose(self.wins, self.sig, 3))
        self.sig["205"] += 1
        self.assertEqual(s.choose(self.wins, self.sig, 3), "5")
        s.observed("5", self.wins["5"], self.sig, 3, True)
        self.assertIsNone(s.choose(self.wins, self.sig, 3))
        self.assertIn(s.choose(self.wins, {}, 5), self.wins.keys() - {"5"})

    def test_interlock(self):
        m = Mock(controllable=True)
        frame = Mock(size=(1920, 1080))
        for w in (None, dict(self.wins["1"], tab=False), dict(self.wins["1"], x=-1)):
            with (
                patch.object(self.stack, "snapshot", return_value=({}, False, {})),
                self.assertRaises(ValueError),
            ):
                self.stack.bring(m, "1", frame, w)
        m.read.assert_not_called()
        with (
            patch.object(self.stack, "snapshot", return_value=(self.wins, True, {})),
            self.assertRaises(ValueError),
        ):
            self.stack.bring(m, "1", frame, self.wins["1"])
        self.assertEqual(m.read.call_count, 1)

    def test_expired_signal(self):
        with patch.object(
            self.stack,
            "remote",
            return_value=b'100\n{"hostPID":1,"windows":[],"foreground":true,"state":"running","at":90,"counts":{"201":9}}',
        ):
            self.assertFalse(self.stack.snapshot()[2])


if __name__ == "__main__":
    unittest.main()
