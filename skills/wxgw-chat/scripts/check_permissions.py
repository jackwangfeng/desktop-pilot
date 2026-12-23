import json
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import capabilities as caps
from chat import Store
from draft import generate
from screen import tick


class PermissionsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.s = Store("a", "r", self.root / "db")
        self.addCleanup(self.s.db.close)
        self.config = self.root / "permissions.json"
        env = patch.dict(os.environ, WXGW_POLICY=str(self.config))
        env.start()
        self.addCleanup(env.stop)
        self.sent = []
        self.event = "a" * 64

    def allow(self, *items):
        self.config.write_text(json.dumps({"a": {"r": items}}))
        self.config.chmod(0o600)

    def test_deny(self):
        self.assertFalse(caps.allowed(self.s))
        self.allow("shell", "transfer", "image", "fetch")
        self.assertEqual(caps.allowed(self.s), {"image"})
        self.assertFalse(caps.allowed(SimpleNamespace(scope='["a","other"]')))
        self.config.chmod(0o666)
        self.assertFalse(caps.allowed(self.s))
        self.config.write_text("invalid")
        self.assertFalse(caps.allowed(self.s))

    def test_router(self):
        for name in ["WRITE", "DRAW", "RUN_COMMAND", "EDIT_FILE"]:
            out = json.dumps({"action": name, "topic": "小鲸鱼", "answer": "文" * 500})
            with patch(
                "draft.subprocess.run", return_value=SimpleNamespace(stdout=out)
            ):
                if name in ("WRITE", "DRAW"):
                    self.assertEqual(
                        generate({"recent": [], "related": []})[0], "DECLINE"
                    )
                else:
                    with self.assertRaises(ValueError):
                        generate(
                            {"recent": [], "related": []}, permissions=caps.CAPABILITIES
                        )

    def test_renderer(self):
        self.assertIn("image_generation", caps.command(True))
        with patch("capabilities.subprocess.run") as process:
            for text in ["/etc/file", "https://example.com", "../foo", "a; cat foo"]:
                with self.assertRaises(ValueError):
                    caps.render(text)
            self.assertFalse(process.called)
        with self.assertRaises(ValueError):
            caps.png_from_run(
                '{"type":"thread.started","thread_id":"../foo"}', self.root
            )

    def transport(self, op, event=None, text=None):
        if op == "check":
            return "changed " + self.event
        if op == "skip":
            return ""
        self.sent.append((op, text))
        return "sent"

    def cycle(self, obj):
        with (
            patch("draft.ocr", return_value=""),
            patch(
                "draft.subprocess.run",
                return_value=SimpleNamespace(stdout=json.dumps(obj)),
            ),
            patch("chat.embed", return_value=None),
        ):
            return tick(self.s, self.transport, "example", settle=0)

    def test_long(self):
        self.allow("long_text")
        result = self.cycle(
            {"action": "WRITE", "topic": "写故事", "answer": "猫" * 500}
        )
        self.assertEqual(result, "sent")
        self.assertEqual(self.sent, [("reply", "AI：" + "猫" * 500 + "\n")])

    def test_picture(self):
        self.allow("image")
        with patch("capabilities.render", return_value=b"png") as render:
            obj = {"action": "DRAW", "topic": "白色鲸鱼", "answer": ""}
            self.assertEqual(self.cycle(obj), "sent")
            self.assertEqual(self.cycle(obj), "skip sent")
            self.assertEqual(self.sent, [("picture", "cG5n")])
            self.assertIsNone(caps.generate_once(self.s, "b" * 64, "白色鲸鱼"))
            self.assertEqual(render.call_count, 1)
            self.s.reset()
            self.assertIsNone(caps.image_for(self.s, self.event))

    def test_revocation(self):
        self.s.screen_draft(self.event, "story", "AI：" + "猫" * 500)
        self.assertEqual(self.cycle({}), "permission revoked")
        self.assertFalse(self.sent)


if __name__ == "__main__":
    unittest.main()
