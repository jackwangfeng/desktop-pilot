import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

from mac_routines import check_events
from score_wizard import STEPS, main, score, score_file


def log(*names, value="Hazel"):
    return "".join(f"{10 + i / 10} {n} {value}\n" for i, n in enumerate(names))


class ScoreTest(unittest.TestCase):
    def test_pass(self):
        r = score(log(*STEPS), start=9.5)
        self.assertTrue(r["passed"] and r["completed"])
        self.assertEqual(r["app_ms"], 800.0)

    def test_trap_fails_but_completes(self):
        r = score(
            log("Search", "Trap", "Trap", "Details", "Preview", "Finish"), start=9
        )
        self.assertEqual(
            (r["passed"], r["completed"], r["misclicks"]), (False, True, 2)
        )
        self.assertIsNone(r["app_ms"])

    def test_blind_clicks(self):
        r = score(log("Search", "Trap", "Trap", "Trap"))
        self.assertEqual(r["misclicks"], 3)
        self.assertEqual(r["missing"], STEPS[1:])
        self.assertFalse(r["completed"])

    def test_duplicate(self):
        r = score(log("Search", "Details", "Details", "Preview", "Finish"))
        self.assertEqual(r["duplicates"], {"Details": 2})
        self.assertFalse(r["passed"] or r["completed"] or r["out_of_order"])

    def test_missing(self):
        r = score(log("Search", "Details", "Finish"))
        self.assertEqual(r["missing"], ["Preview"])
        self.assertFalse(r["passed"] or r["out_of_order"])

    def test_order(self):
        r = score(log("Search", "Preview", "Details", "Finish"))
        self.assertTrue(r["out_of_order"])
        self.assertFalse(r["passed"])

    def test_unexpected(self):
        r = score(log(*STEPS, "Reset"))
        self.assertEqual(r["unexpected"], ["Reset"])
        self.assertFalse(r["passed"])

    def test_fields(self):
        for value in ("", "hazel", "Hazel ", "Hazel Hazel"):
            with self.subTest(value=value):
                r = score(log(*STEPS, value=value))
                self.assertEqual(r["field_errors"], [0, 1, 2, 3])
                self.assertFalse(r["passed"])
        self.assertTrue(score(log(*STEPS, value="a b"), value="a b")["passed"])

    def test_times(self):
        self.assertEqual(score(log(*STEPS), start=10.05)["time_errors"], [0])
        back = "2 Search Hazel\n1 Details Hazel\n3 Preview Hazel\n4 Finish Hazel\n"
        self.assertEqual(score(back)["time_errors"], [1])
        self.assertFalse(score(back)["passed"])

    def test_malformed(self):
        for line in ("garbage", "x Search Hazel", "nan Search Hazel", "11 Search"):
            with self.subTest(line=line):
                r = score(log(*STEPS) + line + "\n")
                self.assertEqual(r["malformed_lines"], [5])
                self.assertFalse(r["passed"])

    def test_files_cli_and_existing_checker(self):
        with tempfile.TemporaryDirectory(dir=".") as folder:
            path = Path(folder) / "e.events"
            r = score_file(path)
            self.assertFalse(r["file_exists"] or r["passed"])
            self.assertEqual(r["missing"], STEPS)
            for names, code in ((STEPS, 0), (["Search", "Trap"], 1), (STEPS[:3], 1)):
                path.write_text(log(*names))
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(main([str(path), "--start", "9"]), code)
                r = json.loads(out.getvalue())
                self.assertEqual(
                    (r["passed"], r["app_ms"]), check_events(path, "Wizard", 9)
                )


if __name__ == "__main__":
    unittest.main()
