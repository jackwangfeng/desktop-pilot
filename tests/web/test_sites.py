import unittest

from web_agent import site_action


class TestCommands(unittest.TestCase):
    def test_element(self):
        table = {12: {"role": "AXTextField"}}
        self.assertEqual(
            site_action("type #12 New York", table), ["element", 12, "New York"]
        )
        self.assertEqual(site_action("click #12", table), ["element", 12, None])
        self.assertEqual(site_action("click 1023 767", table), ["click", 1023, 767])

    def test_reject(self):
        for line in (
            "click 1024 20",
            "click -1 100",
            "click 1 768",
            "type #1",
            "click #5",
            "click #1 text",
            "type #1 A\nB",
            "key ctrl+s",
        ):
            with self.subTest(line=line), self.assertRaises(ValueError):
                site_action(line, {1: {"role": "AXTextField"}})
