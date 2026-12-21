import json
import unittest
from unittest.mock import AsyncMock, patch

import httpx
from live_decision import decide
from PIL import Image


class TestDecision(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.image = Image.new("RGB", (300, 200))
        self.state = {
            "window": {"rect": [100, 50, 300, 200]},
            "controls": [
                {
                    "rect": [100, 50, 100, 20],
                    "name": "741258",
                    "id": "secret-label",
                    "actions": [],
                    "enabled": True,
                    "role": "label",
                },
                {
                    "rect": [100, 100, 100, 20],
                    "name": "Ticket",
                    "id": "secret-entry",
                    "actions": ["set_text"],
                    "enabled": True,
                    "role": "text",
                },
                {
                    "rect": [100, 150, 100, 20],
                    "name": "Verify",
                    "id": "secret-button",
                    "actions": ["invoke"],
                    "enabled": True,
                    "role": "push-button",
                },
                {
                    "rect": [100, 180, 100, 20],
                    "name": "Delete",
                    "id": "secret-delete",
                    "actions": ["invoke"],
                    "enabled": True,
                    "role": "push-button",
                },
            ],
        }
        self.goal = "Fill the ticket and press Verify."

    async def ask(self, response, reason="stop"):
        result = httpx.Response(
            200,
            request=httpx.Request("POST", "http://localhost"),
            json={
                "choices": [{"finish_reason": reason, "message": {"content": response}}]
            },
        )
        with patch(
            "httpx.AsyncClient.post", new=AsyncMock(return_value=result)
        ) as post:
            action = await decide(1234, self.image, self.state, self.goal, [])
            content = post.call_args.kwargs["json"]["messages"][1]["content"]
            self.assertTrue(
                content[0]["image_url"]["url"].startswith("data:image/png;base64,")
            )
            self.assertNotIn("secret-", content[1]["text"])
            self.assertEqual(
                json.loads(content[1]["text"])["controls"][0]["rect"], [0, 0, 100, 20]
            )
            return action

    async def test_actions(self):
        self.assertEqual(
            await self.ask("set_text 2 741258"),
            {"op": "set_text", "id": "secret-entry", "value": "741258"},
        )
        self.assertEqual(
            await self.ask("invoke #3"),
            {"op": "invoke", "id": "secret-button", "value": None},
        )
        self.assertEqual(await self.ask("done"), {"op": "done"})

    async def test_reject(self):
        for line in [
            "invoke 0",
            "invoke 99",
            "invoke 3\ndone",
            "invoke 2",
            "invoke 4",
            "invoke 3 now",
            "set_text 2 999999",
            "set_text 1 741258",
        ]:
            with self.subTest(line=line), self.assertRaises(ValueError):
                await self.ask(line)
        with self.assertRaises(ValueError):
            await self.ask("invoke 3", "length")
        self.state["controls"][2]["enabled"] = False
        with self.assertRaises(ValueError):
            await self.ask("invoke 3")
