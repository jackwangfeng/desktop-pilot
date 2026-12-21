import unittest
from unittest.mock import Mock

from live_channel import LiveBridge
from native_core import Core
from PIL import Image


class TestLive(unittest.TestCase):
    def setUp(self):
        self.bridge = Mock(core=Core(True))
        self.capture = Mock(reads=1, damage_enabled=True)
        self.capture.grab.return_value = Image.new("RGB", (40, 40), "white")
        self.data = {"window": {"rect": [1, 2, 40, 40]}, "controls": []}
        self.bridge.snapshot.return_value = (self.data, {})
        self.live = LiveBridge(self.bridge, self.capture)

    def test_frame_identity(self):
        a = self.live.observe(None)
        b = self.live.observe(a["video"]["seq"])
        self.assertEqual(a["frame"], b["frame"])
        self.assertNotIn("window", b)
        self.bridge.snapshot.return_value = (
            {**self.data, "window": {"rect": [13, 5, 40, 40]}},
            {},
        )
        c = self.live.observe(b["video"]["seq"])
        self.assertEqual(c["video"]["kind"], "same")
        self.assertNotEqual(c["frame"], a["frame"])
        with self.assertRaisesRegex(ValueError, "expired_frame"):
            self.live.handle({"frame": a["frame"], "op": "invoke", "id": "x"})
        self.bridge.execute.assert_not_called()

    def test_image_guard(self):
        a = self.live.observe(None)
        self.capture.grab.return_value = Image.new("RGB", (40, 40), "yellow")
        with self.assertRaisesRegex(ValueError, "stale_image"):
            self.live.handle({"frame": a["frame"], "op": "invoke", "id": "x"})
        self.bridge.execute.assert_not_called()
        self.capture.grab.assert_called_with(force=True)

    def test_reject_downgrade(self):
        for op in ("observe", "encode"):
            frame = self.live.observe(None)["frame"]
            with self.assertRaisesRegex(ValueError, "invalid_action"):
                self.live.handle({"op": op})
            with self.assertRaisesRegex(ValueError, "expired_frame"):
                self.live.handle({"op": "invoke", "id": "x", "frame": frame})
        self.bridge.execute.assert_not_called()

    def test_reject_inconsistent_pair(self):
        frame = self.live.observe(None)["frame"]
        self.bridge.snapshot.side_effect = [
            (self.data, {}),
            ({**self.data, "controls": [{}]}, {}),
        ]
        with self.assertRaisesRegex(ValueError, "unstable_window"):
            self.live.observe(None)
        self.bridge.snapshot.side_effect = None
        with self.assertRaisesRegex(ValueError, "expired_frame"):
            self.live.handle({"op": "invoke", "id": "x", "frame": frame})
        self.bridge.execute.assert_not_called()
