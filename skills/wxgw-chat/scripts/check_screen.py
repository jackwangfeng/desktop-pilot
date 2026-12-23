import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chat import Store
from screen import tick


class TransportTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.db = Path(folder.name) / "test.db"
        self.s = Store("test", "example", self.db)
        self.addCleanup(self.s.db.close)
        self.frame = "a" * 64
        self.reply = []
        self.ack = "sent"
        for target, value in (
            ("draft.generate", ("REPLY", "问候", "你好")),
            ("draft.ocr", "问候"),
            ("chat.embed", None),
        ):
            stub = patch(target, return_value=value)
            stub.start()
            self.addCleanup(stub.stop)

    def run_transport(self, op, event=None, text=None):
        if op == "check":
            return "changed " + self.frame
        self.assertEqual(event, self.frame)
        if op == "reply":
            self.reply.append(text)
            return self.ack

    def cycle(self):
        return tick(self.s, self.run_transport, "image", settle=0)

    def test_replay(self):
        self.assertEqual(self.cycle(), "sent")
        self.assertEqual(self.cycle(), "skip sent")
        self.assertEqual(self.reply, ["AI：你好\n"])

    def test_interruption(self):
        with (
            patch.object(self.s, "screen_draft", side_effect=OSError),
            self.assertRaises(OSError),
        ):
            self.cycle()
        self.assertEqual(self.s.batch(), [])
        self.assertEqual(self.cycle(), "sent")

    def test_unknown_receipt(self):
        self.ack = "unknown"
        self.assertEqual(self.cycle(), "receipt unknown")
        self.s.db.close()
        self.s = Store("test", "example", self.db)
        self.addCleanup(self.s.db.close)
        self.assertEqual(self.cycle(), "receipt unknown")
        self.assertEqual(len(self.reply), 1)
        self.assertEqual(self.s.context("")["recent"], [])

    def test_stale(self):
        def changed(*args, **kwargs):
            self.frame = "b" * 64
            return "REPLY", "旧问题", "旧草稿"

        with patch("draft.generate", side_effect=changed):
            self.assertEqual(self.cycle(), "settling")
        self.assertEqual(self.reply, [])
        self.assertEqual(self.cycle(), "sent")


if __name__ == "__main__":
    unittest.main()
