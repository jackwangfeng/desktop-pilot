import unittest
from analyze import metrics


class DragMetricsTest(unittest.TestCase):
    def setUp(self):
        self.pointer = [(8*i, 500 - abs(100-i)*5) for i in range(201)]
        self.frames = [(t+64, 400+x) for t, x in self.pointer]

    def test_fixed_lag(self):
        row = metrics(0, 400, self.frames, self.pointer, 1600)
        for key in ("lag50_ms", "lag95_ms", "onset_ms", "reverse_ms"):
            self.assertEqual(row[key], 64)
        self.assertEqual(row["settle_ms"], 56)
        self.assertEqual(row["error50_px"], 40)
        self.assertEqual(row["stalls100"], 0)

    def test_hitch(self):
        row = metrics(0, 400, self.frames[:10]+self.frames[30:], self.pointer, 1600)
        self.assertEqual(row["stalls100"], 1)
        self.assertEqual(row["lag50_ms"], 64)
        self.assertGreater(row["lag95_ms"], 64)

    def test_reject_incomplete(self):
        for frames in [self.frames[:-6], [(t, -1) for t, _ in self.frames]]:
            with self.assertRaises(ValueError):
                metrics(0, 400, frames, self.pointer, 1600)


if __name__ == "__main__":
    unittest.main()
