"""Offline checks. Run PYTHONPATH=scripts python3 tests/office/test_actions.py."""

import json
import re
import unittest

from desktop_agent import grammar, translate


class ActionTests(unittest.TestCase):
    def test_read_only_and_focus_loss(self):
        for app, history in [("Calc", []), ("Writer", [["failed", "focus_lost"]])]:
            pattern = grammar(app, "Writer", history, False)
            self.assertRegex('["focus","Writer","224"]', pattern)
            self.assertNotRegex('["replace","224"]', pattern)

    def test_window_specific_actions(self):
        for app, allowed, forbidden in [
            ("Calc", "fill", "replace"),
            ("Writer", "replace", "fill"),
        ]:
            pattern = grammar(app, app, [], False)
            action = f'["{allowed}","PO5277"]'
            self.assertIsNotNone(re.fullmatch(pattern, action))
            self.assertEqual(translate(json.loads(action), 37)[1]["frame_id"], 37)
            self.assertNotRegex(f'["{forbidden}","PO5277"]', pattern)
            self.assertNotRegex('["done"]', pattern)
            self.assertRegex('["done"]', grammar(app, app, [], True))
            for bad in ['["key","ctrl+o"]', '["type","=A1"]', '["fill","text","42"]']:
                self.assertNotRegex(bad, pattern)

    def test_direct_select(self):
        rule = grammar("Calc", "Calc", [], False, direct=True)
        self.assertRegex('["select","D7"]', rule)
        self.assertNotRegex('["select","A0"]', rule)
        self.assertNotRegex('["fill","abc"]', rule)
        self.assertNotRegex(
            '["select","D7"]', grammar("Writer", "Writer", [], False, direct=True)
        )
        rule = grammar(
            "Calc", "Calc", [["Calc", ["select", "D7"], "ok"]], False, direct=True
        )
        self.assertRegex('["fill","abc"]', rule)
        self.assertEqual(translate(["select", "D7"], 12)[1]["frame_id"], 12)

    def test_stale_edit(self):
        history = [
            ["Calc", ["select", "B2"], "ok"],
            ["Calc", ["fill", "abc"], "not dispatched", "stale_frame"],
        ]
        self.assertRegex(
            '["fill","abc"]', grammar("Calc", "Calc", history, False, True)
        )
        history.append(["Calc", ["fill", "abc"], "ok"])
        self.assertNotRegex(
            '["fill","abc"]', grammar("Calc", "Calc", history, False, True)
        )

    def test_unknown_actions(self):
        for action in [
            None,
            ["launch", "app"],
            ["click", True, False],
            ["type", "x", "y"],
        ]:
            with self.assertRaises(ValueError):
                translate(action, 4)


if __name__ == "__main__":
    unittest.main()
