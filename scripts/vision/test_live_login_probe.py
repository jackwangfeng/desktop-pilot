import unittest
from contextlib import contextmanager
from unittest.mock import patch

from scripts.vision import live_login_probe as probe


class LoginProbeTests(unittest.TestCase):
    def simulate(self, case, signal=None, received=True):
        @contextmanager
        def gate(model, condition, stats, *, diagnostics):
            self.assertEqual(model, "gpt-live-1.2")
            self.assertTrue(diagnostics)

            def push(png, turn):
                if turn == signal:
                    stats["first_signal_turn"] = turn
                    return True
                return False

            yield push
            stats.update(closed=True, encoded=50, receiver_report=received,
                         signal_count=int(signal is not None))

        with patch.object(probe, "video_gate", gate), patch.object(
            probe, "frame", return_value="fixture"
        ), patch.object(probe.time, "sleep"):
            return probe.trial(case)

    def test_countdown_requires_new_signal(self):
        self.assertFalse(self.simulate("sent", 31)["matched"])
        self.assertFalse(self.simulate("sent")["matched"])
        self.assertTrue(self.simulate("sent", 37)["matched"])

    def test_negative_controls(self):
        for case in ("idle", "error"):
            self.assertFalse(self.simulate(case, 40)["matched"])
            self.assertTrue(self.simulate(case)["matched"])
            self.assertFalse(self.simulate(case, received=False)["transport_ok"])
