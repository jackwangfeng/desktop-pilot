"""Regression tests with scripted model streams, independent of the live endpoint."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import httpx

import web_stream
from web_recovery import Progress, confirmation, page_hint, signature


def control(title, x=10, y=20, value="", role="AXButton"):
    return dict(title=title, role=role, x=x, y=y, w=10, h=10, value=value, enabled=True)


def table(elements):
    return SimpleNamespace(
        elements=elements,
        get=elements.get,
        lines=lambda: [f"#{i} {el['title']}" for i, el in elements.items()],
    )


class Recovery(unittest.TestCase):
    def test_readback_after_layout_change_is_not_write_permission(self):
        before = control("Notes", role="AXTextArea")
        moved = control("Notes", role="AXTextArea", y=60, value="A")
        self.assertIs(web_stream.readback(table({7: moved}), 7, before), moved)
        self.assertFalse(web_stream.same_field(before, moved))
        self.assertIsNone(web_stream.readback(table({7: moved, 8: before}), 7, before))

    def test_repaint_and_renumbering(self):
        progress = Progress()
        first = table({1: control("Next")})
        second = table({7: control("Next")})
        progress.sent(progress.prepare(["element", 1, None], first))
        with self.assertRaisesRegex(ValueError, "repeated_action"):
            progress.prepare(["element", 7, None], second)
        self.assertFalse(confirmation("VERIFIED #7", second, signature(first)))
        self.assertFalse(confirmation("VERIFIED #9", second, ()))
        self.assertFalse(confirmation("VERIFIED #7\nclick #7", second, ()))
        self.assertEqual(
            [progress.observe(first) for _ in range(4)], [True, True, True, False]
        )

    def test_every_cited_control_must_have_changed(self):
        current = table(
            {1: control("Date", value="12"), 3: control("Include", value="true")}
        )
        self.assertTrue(confirmation("VERIFIED #1 #3", current, ()))
        self.assertFalse(confirmation("VERIFIED #1 #1", current, ()))
        self.assertFalse(confirmation("VERIFIED #1 #4", current, ()))
        self.assertFalse(
            confirmation(
                "VERIFIED #1 #3", current, signature(table({2: current.get(3)}))
            )
        )

    def test_page_size_persists_on_short_final_page(self):
        def page(n, count):
            controls = {
                k: control(
                    str(i), k * 10, 150, "current page" if n == i else "", "AXLink"
                )
                for k, i in enumerate([1, 2, 3], 6)
            }
            for i in range(count):
                controls[19 + i] = control("item", 7, 20 + i * 20, role="AXLink")
            return table(controls)

        progress = Progress()
        self.assertIn(
            "click #8", page_hint(page(1, 4), "Select the 10th item", progress)
        )
        self.assertIn("click #20", page_hint(page(3, 2), "点第10条", progress))
        self.assertFalse(page_hint(page(0, 3), "Select the 10th item", progress))

    def test_submit_does_not_reset_when_page_changes(self):
        p = Progress()
        p.sent(p.prepare(["element", 2, None], table({2: control("Save")})))
        with self.assertRaisesRegex(ValueError, "submission_already_attempted"):
            p.prepare(["key", "Enter"], table({1: control("Other")}))


class Session:
    def __init__(self, outcomes):
        self.outcomes = iter(outcomes)
        self.writes = []
        self.state = table({1: control("Submit"), 2: control("Open")})
        self.text = "Before"

    async def call_tool(self, name, args):
        assert name == "observe"
        return SimpleNamespace(
            isError=False,
            content=[None, SimpleNamespace(data="")],
            structuredContent={"frame_id": 1},
        )

    async def wait_for(self, *args):
        return self.state

    async def visible_text(self):
        return self.text

    async def element(self, el, *args, **kwargs):
        self.writes.append(el["title"])
        outcome = next(self.outcomes)
        if outcome == "success":
            self.state = table({4: control("Receipt")})
            self.text = "Receipt issued"
            return await self.call_tool("observe", {})
        if outcome == "partial":
            self.state = table({1: control("Submit"), 4: control("Pending")})
            return await self.call_tool("observe", {})
        if outcome == "unchanged":
            return await self.call_tool("observe", {})
        if outcome == "stale_frame":
            self.state = table({5: control("New target")})
        return SimpleNamespace(
            isError=True, content=[SimpleNamespace(text=json.dumps({"error": outcome}))]
        )


class DelayedEdit(Session):
    def __init__(self, replacement):
        super().__init__([])
        self.state = table({7: control("Query", role="AXTextArea")})
        self.replacement = replacement
        self.reads = 0

    async def element(self, el, text, *args, **kwargs):
        if self.writes:
            assert kwargs["empty_only"] and not kwargs["replace"]
        self.writes.append(text)
        self.state = table({7: dict(el, value=text)})
        self.reads = 0
        return await self.call_tool("observe", {})

    async def wait_for(self, *args):
        self.reads += 1
        if self.reads == 4 and len(self.writes) == 1:
            self.state = table({7: dict(self.state.get(7), value=self.replacement)})
        return self.state


class Streams(unittest.IsolatedAsyncioTestCase):
    async def execute(self, responses, outcomes, session=None):
        session = session or Session(outcomes)
        result = {"steps": []}
        replies = iter(responses)

        def handle(request):
            body = json.loads(request.content)
            answer = next(replies)
            if body.get("stream"):
                chunks = [{"delta": {"content": answer}}, {"finish_reason": "stop"}]
                return httpx.Response(
                    200,
                    text="".join(
                        "data: " + json.dumps({"choices": [c]}) + "\n" for c in chunks
                    )
                    + "data: [DONE]\n",
                )
            self.assertNotIn("Previous:", str(body))
            content, reason = answer
            return httpx.Response(
                200,
                json={
                    "choices": [
                        {"message": {"content": content}, "finish_reason": reason}
                    ]
                },
            )

        client = httpx.AsyncClient(transport=httpx.MockTransport(handle))
        with TemporaryDirectory() as tmp, patch.object(
            web_stream, "preview", return_value=""
        ), patch.object(web_stream.httpx, "AsyncClient", return_value=client):
            await web_stream.run(session, "Get a receipt", Path(tmp), result, 1)
        return session.writes, result["status"]

    @patch.object(web_stream, "EDIT_SETTLE_SECONDS", 0)
    async def test_delayed_clear_requires_same_field_and_command(self):
        run = ["type #7 Lakes\ndone", ("VERIFIED #7", "stop")]
        self.assertEqual(
            await self.execute(run * 2, [], DelayedEdit("")),
            (["Lakes", "Lakes"], "done"),
        )
        self.assertEqual(
            await self.execute(run, [], DelayedEdit("other input")),
            (["Lakes"], "unverified"),
        )
        self.assertEqual(
            await self.execute(run + ["click #7\ndone"], [], DelayedEdit("")),
            (["Lakes"], "unverified"),
        )

    @patch.object(web_stream, "EDIT_SETTLE_SECONDS", 0)
    async def test_loading_defers_plan_and_reobserves(self):
        session = DelayedEdit("Lakes")
        ready = iter([False, True, True])

        async def document_ready():
            return next(ready)

        session.document_ready = document_ready
        self.assertEqual(
            await self.execute(
                ["type #7 Old\ndone", "type #7 Lakes\ndone", ("VERIFIED #7", "stop")],
                [],
                session,
            ),
            (["Lakes"], "done"),
        )

    async def test_submit_cuts_off_speculative_commands(self):
        self.assertEqual(
            await self.execute(
                ["click #1\nclick #2\nlook", ("VERIFIED #4", "stop")], ["success"]
            ),
            (["Submit"], "done"),
        )

    async def test_timeout_no_replay(self):
        self.assertEqual(
            await self.execute(
                ["click #1\ndone", ("TEXT Before", "stop")], ["total_timeout"]
            ),
            (["Submit"], "uncertain_action"),
        )

    async def test_replan_after_safe_rejection(self):
        self.assertEqual(
            await self.execute(
                [
                    "click #2\nclick #1\ndone",
                    "click #5\ndone",
                    ("TEXT Receipt issued", "stop"),
                ],
                ["stale_frame", "success"],
            ),
            (["Open", "New target"], "done"),
        )

    async def test_unverified_commit_stops(self):
        for answer in [
            ("VERIFIED #1", "stop"),
            ("VERIFIED #4", "length"),
            ("TEXT imaginary", "stop"),
        ]:
            self.assertEqual(
                await self.execute(["click #1\ndone", answer], ["partial"]),
                (["Submit"], "unverified"),
            )

    async def test_failed_check_replans(self):
        self.assertEqual(
            await self.execute(
                [
                    "done",
                    "click #2\ndone",
                    ("VERIFIED #4", "stop"),
                ],
                ["success"],
            ),
            (["Open"], "done"),
        )
