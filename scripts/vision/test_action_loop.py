import unittest
from unittest.mock import patch

from action_loop import GuardedActions


class TestActions(unittest.TestCase):
    def setup_loop(self, frames):
        self.events = []
        it = iter(frames)

        def read(ev):
            if ev:
                self.events.append(ev)
            value = next(it)
            if value == "lost":
                raise OSError("lost")
            return value

        self.loop = GuardedActions(read, lambda v: v != "elsewhere")

    def submit(self):
        return self.loop.submit(
            "verify",
            "submit",
            lambda v: v in ("filled", "exact"),
            lambda v: v == "exact",
            lambda v: v == "receipt",
        )

    def test_immediate_and_delayed(self):
        for frames in (
            ["filled", "exact", "receipt"],
            ["filled", "filled", "exact", "pending", "receipt"],
        ):
            self.setup_loop(frames)
            self.assertEqual(self.submit(), "receipt")
            with self.assertRaises(RuntimeError):
                self.submit()
            self.assertEqual(self.events, ["verify", "submit"])

    def test_no_replay(self):
        self.setup_loop(["filled", "exact", "lost"])
        with self.assertRaises(OSError):
            self.submit()
        with self.assertRaises(RuntimeError):
            self.submit()
        self.assertEqual(self.events, ["verify", "submit"])

    def test_target_changed(self):
        self.setup_loop(["filled", "elsewhere"])
        with self.assertRaises(RuntimeError):
            self.submit()
        self.assertEqual(self.events, ["verify"])

    def test_timeout(self):
        self.setup_loop(["filled", "pending"])
        with (
            patch("action_loop.monotonic", side_effect=[0, 0, 0, 4]),
            self.assertRaises(TimeoutError),
        ):
            self.submit()
        with self.assertRaises(RuntimeError):
            self.submit()
        self.assertEqual(self.events, ["verify"])

    def test_slow_readback_requires_fresh_match(self):
        self.setup_loop(["filled", "exact", "filled"])
        with (
            patch("action_loop.monotonic", side_effect=[0, 0, 0, 0, 0.1, 0.1]),
            self.assertRaises(RuntimeError),
        ):
            self.submit()
        self.assertEqual(self.events, ["verify"])


if __name__ == "__main__":
    unittest.main()
