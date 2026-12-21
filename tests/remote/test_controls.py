import unittest
from unittest.mock import Mock

from native_core import Core
from remote_controls import Bridge


class ControlsTest(unittest.TestCase):
    def setUp(self):
        self.bridge = Bridge.__new__(Bridge)
        self.bridge.core = Core(True)
        self.node = Mock()
        self.bridge.snapshot = Mock(
            return_value=(
                {"controls": [{"id": "one", "enabled": True, "actions": ["invoke"]}]},
                {"one": self.node},
            )
        )
        frame = self.bridge.handle({"op": "observe"})
        self.request = {"op": "invoke", "id": "one", "frame": frame["frame"]}

    def reject(self, message):
        with self.assertRaisesRegex(ValueError, message):
            self.bridge.handle(self.request)
        self.node.do_action.assert_not_called()

    def test_default_read_only(self):
        self.bridge.core = Core()
        self.request["frame"] = self.bridge.handle({"op": "observe"})["frame"]
        self.reject("read_only")

    def test_no_live_or_encode(self):
        for op in ("live", "encode"):
            with self.assertRaisesRegex(ValueError, "invalid_action"):
                self.bridge.handle({"op": op})
            self.reject("expired_frame")

    def test_changed_controls(self):
        self.bridge.snapshot.return_value[0]["controls"][0]["enabled"] = False
        self.reject("stale_controls")

    def test_edit(self):
        self.bridge.snapshot.return_value[0]["controls"][0]["actions"] = ["set_text"]
        frame = self.bridge.handle({"op": "observe"})["frame"]
        edit = {"op": "set_text", "frame": frame, "id": "one", "value": "Desk 42"}
        self.assertEqual(self.bridge.handle(edit), {"ok": True})
        self.node.set_text_contents.assert_called_once_with("Desk 42")

    def test_wrong_object(self):
        self.request["id"] = "other"
        self.reject("invalid_action")
        self.reject("expired_frame")

    def test_action_consumes_frame(self):
        self.assertTrue(self.bridge.handle(self.request)["ok"])
        with self.assertRaisesRegex(ValueError, "expired_frame"):
            self.bridge.handle(self.request)
        self.node.do_action.assert_called_once_with(0)
