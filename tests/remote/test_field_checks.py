import unittest

import field_checks


class Node:
    def __init__(self, value):
        self.value = value

    def get_character_count(self):
        return len(self.value)


def read(node, start, end):
    assert (start, end) == (0, -1)
    return node.value


class FieldChecks(unittest.TestCase):
    def setUp(self):
        self.nodes = {"field": Node("")}
        self.rows = [
            {"name": "Code", "id": "field", "actions": ["set_text"], "role": "entry"},
            {"name": "342859", "role": "label", "enabled": True},
        ]
        self.config = field_checks.validate({"Code": {"digits_from_label": 6}})

    def resolve(self):
        return field_checks.resolve(self.config, self.rows, self.nodes, read)

    def test_write_and_recheck(self):
        expected = self.resolve()
        self.assertTrue(self.rows[0]["empty"])
        field_checks.check_write(
            {"op": "set_text", "id": "field", "value": "342859"},
            expected,
            self.nodes,
            read,
        )
        self.nodes["field"].value = "342859"
        self.resolve()
        self.assertTrue(self.rows[0]["matches_expected"])
        field_checks.check_write({"op": "invoke"}, expected, self.nodes, read)
        self.nodes["field"].value = "999999"
        with self.assertRaisesRegex(ValueError, "field_value_mismatch"):
            field_checks.check_write({"op": "invoke"}, expected, self.nodes, read)
        with self.assertRaisesRegex(ValueError, "field_occupied"):
            field_checks.check_write(
                {"op": "set_text", "id": "field", "value": "342859"},
                expected,
                self.nodes,
                read,
            )

    def test_conflict_and_privacy(self):
        self.config = {"Code": "expected"}
        self.nodes["field"].value = "original"
        expected = self.resolve()
        self.assertFalse(self.rows[0]["matches_expected"])
        self.assertNotIn("original", str(self.rows))
        with self.assertRaisesRegex(ValueError, "field_value_mismatch"):
            field_checks.check_write(
                {"op": "set_text", "id": "field", "value": "other"},
                expected,
                self.nodes,
                read,
            )

    def test_no_guess_on_ambiguous_or_missing_source(self):
        self.rows.append(self.rows[1])
        with self.assertRaisesRegex(ValueError, "field_source_ambiguous"):
            self.resolve()
        del self.rows[1:]
        with self.assertRaisesRegex(ValueError, "field_source_ambiguous"):
            self.resolve()
        for config in (
            {},
            {"Code": ""},
            {"Code": {"digits_from_label": True}},
            {"Code": {"digits_from_label": 0}},
        ):
            with self.assertRaises(ValueError):
                field_checks.validate(config)


if __name__ == "__main__":
    unittest.main()
