"""Offline tests for streamed Office actions and failure recovery."""

import asyncio
import json
import tempfile
import unittest
from contextlib import asynccontextmanager
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from stream_actions import parse, plan, receive, run_stream

from bw_bridge import actions


def delta(text, reason=None):
    return (
        b"data: "
        + json.dumps(
            {"choices": [{"delta": {"content": text}, "finish_reason": reason}]}
        ).encode()
        + b"\n"
    )


class Protocol(unittest.TestCase):
    def test_split_and_coalesced_lines(self):
        chunks = [
            b": heartbeat\n",
            delta("focus Wri"),
            delta("ter\nreplace 46"),
            delta("3\nsave", "stop"),
            b"data: [DONE]\n",
        ]
        self.assertEqual(list(actions(chunks)), ["focus Writer", "replace 463", "save"])

    def test_truncated_tail(self):
        for reason in ("length", None, "stop"):
            with self.assertRaises(RuntimeError):
                list(actions([delta("save", reason)]))

    def test_guard(self):
        _, _, expected = plan("edit", "Writer", "Calc", False)
        for cmd in ["select A0", "select Z100", "select A2\nsave", "select B2 extra"]:
            with self.assertRaises(ValueError):
                parse(cmd, expected[1], "Calc", "Calc")
        with self.assertRaises(ValueError):
            parse("fill PO1000", expected[2], "Writer", "Calc")
        with self.assertRaises(ValueError):
            parse("fill =A1", expected[2], "Calc", "Calc")
        self.assertEqual(
            parse("select D4", expected[1], "Calc", "Calc"), ["select", "D4"]
        )


class Streaming(unittest.IsolatedAsyncioTestCase):
    async def test_no_save_after_disconnect(self):
        reader = asyncio.StreamReader()
        reader.feed_data(b'{"action":"save"}\n')
        reader.feed_eof()
        queue = asyncio.Queue()
        with self.assertRaises(RuntimeError):
            await receive(SimpleNamespace(stdout=reader), queue, {}, lambda: 0)
        self.assertTrue(queue.empty())

    async def test_overlap_and_cancel(self):
        # The first plan's last two commands arrive together. A lost focus
        # must invalidate the pending save and require a fresh source read.
        first = asyncio.Event()
        seen = []

        async def fake_request(client, item, queue, turn, ms, joy):
            commands = next(plans)
            queue.put_nowait((commands[0], ms()))
            await asyncio.wait_for(first.wait(), 1)
            for line in commands[1:]:
                queue.put_nowait((line, ms()))
            queue.put_nowait(None)

        @asynccontextmanager
        async def connect():
            yield None

        async def tool(name, args):
            nonlocal window
            if name != "observe":
                seen.append(args["kind"])
                if args["kind"] == "focus":
                    first.set()
                    window = args["value"]
                elif seen == ["focus", "replace"]:
                    return SimpleNamespace(
                        isError=True,
                        content=[SimpleNamespace(text='{"error":"focus_lost"}')],
                    )
            return SimpleNamespace(
                isError=False,
                structuredContent={"window": window, "frame_id": len(seen)},
                content=[None, SimpleNamespace(data="YWJj")],
            )

        window = "Calc"
        plans = iter(
            [
                ["focus Writer", "replace 10", "save"],
                ["focus Calc"],
                ["focus Writer", "replace 20", "save"],
            ]
        )
        result = {"steps": []}
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch("stream_actions.connection", connect),
            patch("stream_actions.request", fake_request),
        ):
            await run_stream(
                SimpleNamespace(call_tool=tool), "copy", Path(tmp), result, "Writer"
            )
        self.assertEqual(seen, ["focus", "replace", "focus", "focus", "replace", "key"])
        self.assertEqual(result["requests"][0]["aborted"], "focus_lost")
        self.assertEqual(result["steps"][-2]["response"], "replace 20")


if __name__ == "__main__":
    unittest.main()
