import unittest
from compare import compare


class Comparison(unittest.TestCase):
    def setUp(self):
        a = ("pilot", dict(lag95_ms=60, gap95_ms=22, stalls100=0))
        b = ("rustdesk", dict(lag95_ms=80, gap95_ms=30, stalls100=0))
        self.records = [a, b, b, a] * 6

    def test_pairing(self):
        self.assertEqual(compare(self.records)["drag_gate"], "pass")
        self.assertEqual(compare(self.records[:16])["drag_gate"], "insufficient")
        with self.assertRaises(ValueError):
            compare(self.records[::-1][:2] + self.records[0:2])

    def test_failed_or_stalled_trial_blocks_claim(self):
        for replacement in [None, dict(lag95_ms=60, gap95_ms=22, stalls100=1)]:
            rows = self.records.copy()
            rows[0] = ("pilot", replacement)
            self.assertEqual(compare(rows)["drag_gate"], "fail")

    def test_inconsistent_wins(self):
        for i in (0, 3, 4, 7, 8):
            self.records[i] = ("pilot", dict(lag95_ms=95, gap95_ms=22, stalls100=0))
        self.assertEqual(compare(self.records)["drag_gate"], "fail")
