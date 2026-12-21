import json
import unittest

from web_stream import commands


async def events(parts, reason="stop", complete=True):
    for part in parts:
        yield "data: " + json.dumps({"choices": [{"delta": {"content": part}}]})
    yield "data: " + json.dumps({"choices": [{"finish_reason": reason}]})
    if complete:
        yield "data: [DONE]"


class StreamTests(unittest.IsolatedAsyncioTestCase):
    async def test_chunks(self):
        self.assertEqual(
            [
                line
                async for line in commands(
                    events(["ty", "pe #12 Mi", "a Reed\ncl", "ick #3\nd", "one"])
                )
            ],
            ["type #12 Mia Reed", "click #3", "done"],
        )

    async def test_no_commit_on_eof(self):
        for stream in (
            events(["done\n"], complete=False),
            events(["type #3 partial"], reason="length"),
            events(["done\nclick #3\n"]),
            events(["click #1\n" * 9]),
        ):
            received = []
            with self.assertRaises(ValueError):
                async for cmd in commands(stream):
                    received.append(cmd)
            self.assertNotIn("done", received)
            self.assertNotIn("type #3 partial", received)
            self.assertLessEqual(len(received), 8)

    async def test_dispatch_before_end(self):
        ready = False

        async def response():
            async for line in events(["click #1\n", "done"]):
                yield line
                self.assertTrue(ready)

        async for cmd in commands(response()):
            if cmd == "click #1":
                ready = True
        self.assertTrue(ready)


class RepeatTests(unittest.TestCase):
    def test_noop(self):
        from web_stream import satisfied

        self.assertTrue(satisfied({"role": "AXRadioButton", "value": "true"}, None))
        self.assertFalse(satisfied({"role": "AXCheckBox", "value": "true"}, None))
        self.assertFalse(satisfied({"role": "AXRadioButton", "value": "false"}, None))
        self.assertTrue(satisfied({"role": "AXTextField", "value": "0"}, "0"))
        self.assertFalse(satisfied({"role": "AXTextField", "value": "0"}, "10"))
        self.assertFalse(satisfied({"role": "AXButton", "value": "0"}, "0"))


class RecoveryTests(unittest.IsolatedAsyncioTestCase):
    async def test_discard_speculative_commands(self):
        from web_stream import guarded_commands

        result = {}
        stream = events(["click #1\nlook\nclick #4\ndone"])
        self.assertEqual(
            [cmd async for cmd in guarded_commands(stream, result)],
            ["click #1", "look"],
        )
        self.assertEqual(result["discarded"], ["after terminal"])
