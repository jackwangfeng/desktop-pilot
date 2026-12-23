import unittest
from rates import score


def sample(code, start, finish, extra=""):
    return f"1 2560 1440 100 0 0 patch {code} {start} 1000 {finish}{extra}"


class Scoring(unittest.TestCase):
    def setUp(self):
        self.draw = [f"{i} {10*i}" for i in range(1, 251)]

    def test_first_valid_observation(self):
        data = [sample(0, 1, 2), sample(1, 11, 14), sample(1, 13, 15),
                sample(2, 19, 21), sample(3, 32, 36)]
        result = score("is90", self.draw, data)
        self.assertEqual(result["matched"], 2)
        self.assertEqual(result["duplicate"], 1)
        self.assertEqual(result["rejected"], 1)
        self.assertEqual(result["missed_pct"], 99.2)
        self.assertEqual(result["gap_p95_ms"], 22)
        self.assertEqual(result["latency_p95_ms"], 6)

    def test_codec(self):
        data = [sample(1, 11, 14, " 18"), sample(2, 21, 25, " 29")]
        with self.assertRaises(ValueError):
            score("cs90", self.draw, data)
        result = score("cs90", self.draw, data + ["verified 2 lossless codec frames"])
        self.assertEqual(result["latency_p95_ms"], 9)
        self.assertEqual(result["codec_check_p95_ms"], 4)

    def test_incomplete_or_locked(self):
        with self.assertRaises(ValueError):
            score("ds60", self.draw, ["line 71 error 80070005"])
        with self.assertRaises(ValueError):
            score("ds60", self.draw[:-1], [])
