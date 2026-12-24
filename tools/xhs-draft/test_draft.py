import unittest
from unittest.mock import Mock, patch

from draft import BODY, EDITOR, HEADER, TITLE, Draft, Reader, Stop
from rehearse import Driver


class Safety(unittest.TestCase):
    def test_wrong_tab(self):
        desktop = Mock()
        guard = Mock()
        guard.read.return_value = (
            "true, 43, https://creator.xiaohongshu.com/publish/publish?target=image"
        )
        driver = Driver(desktop, Mock(), guard, 42)
        with self.assertRaises(Stop):
            driver.click((490, 400))
        desktop.read.assert_not_called()

    def test_duplicate_or_wrong_title(self):
        driver = Mock()
        reader = Mock()
        visible = {HEADER, EDITOR, BODY, TITLE}
        reader.find.side_effect = lambda frame, spec: (
            (490, 400) if spec in visible else None
        )
        with (
            patch("draft.time.monotonic", side_effect=range(100)),
            patch("draft.time.sleep"),
            self.assertRaises(Stop),
        ):
            Draft(driver, reader).fill("测试", "正文")
        driver.text.assert_called_once_with("测试")

    def test_occupied(self):
        driver = Mock()
        reader = Mock()
        reader.find.return_value = None
        with (
            patch("draft.time.monotonic", side_effect=range(100)),
            patch("draft.time.sleep"),
            self.assertRaises(Stop),
        ):
            Draft(driver, reader).fill("测试", "正文")
        driver.click.assert_not_called()
        driver.text.assert_not_called()

    def test_dimensions(self):
        im = Mock(size=(1080, 1920))
        with self.assertRaises(Stop):
            Reader().find(im, HEADER)

    def test_bounds(self):
        driver = Driver(Mock(), Mock(), [], 42)
        with self.assertRaises(Stop):
            driver.click((940, 951))

    def test_filename(self):
        driver = Mock()
        with self.assertRaises(Stop):
            Draft(driver, Mock()).upload("../secret.png")
        driver.click.assert_not_called()

    def test_capture_wrong_tab_discards_frame(self):
        from concurrent.futures import ThreadPoolExecutor

        desktop, guard = Mock(), Mock()
        guard.read.return_value = (
            "false, 42, https://creator.xiaohongshu.com/publish/publish?target=image"
        )
        with ThreadPoolExecutor(max_workers=1) as pool:
            driver = Driver(desktop, Mock(), guard, 42, pool)
            with self.assertRaises(Stop):
                driver.capture()
            desktop.read.assert_called_once_with()

    def test_guard_lost_after_observation(self):
        desktop, guard = Mock(), Mock()
        guard.read.side_effect = [
            "true, 42, https://creator.xiaohongshu.com/publish/publish?target=image",
            Stop("disconnected"),
        ]
        driver = Driver(desktop, Mock(), guard, 42)
        driver.capture()
        with self.assertRaises(Stop):
            driver.click((490, 400))
        desktop.read.assert_called_once_with()

    def test_suggestion_requires_stable_full_width_row(self):
        from PIL import Image

        def dialog(y, right=1178):
            frame = Image.new("RGB", (1920, 1080), "white")
            frame.paste((0, 100, 225), (742, y, right, y + 20))
            return frame

        driver = Mock()
        driver.capture.side_effect = [
            dialog(420, 900),
            dialog(458),
            dialog(410),
            dialog(410),
        ]
        with patch("draft.time.sleep"):
            Draft(driver, None).wait_suggestion()
        self.assertEqual(driver.capture.call_count, 4)
        driver.accept_path.assert_not_called()

    def test_no_selection_no_enter(self):
        from PIL import Image

        driver = Mock()
        driver.capture.return_value = Image.new("RGB", (1920, 1080), "white")
        with (
            patch("draft.time.monotonic", side_effect=range(100)),
            patch("draft.time.sleep"),
            self.assertRaises(Stop),
        ):
            Draft(driver, None).wait_suggestion()
        driver.accept_path.assert_not_called()

    def test_caption_input_limits(self):
        Draft.validate_caption("实测记录", "从 957 ms 到 516 ms。")
        for bad in ("a\nb", "x" * 201, "\t正文", "图文😀", None):
            driver = Mock()
            with self.assertRaises(Stop):
                Draft(driver, Mock()).fill_for_review("实测记录", bad)
            driver.click.assert_not_called()

    def test_caption_requires_current_title_and_blank_body(self):
        for title_ok, blank in [(False, True), (True, False), (True, True)]:
            driver, reader = Mock(), Mock()
            reader.title_matches.return_value = title_ok
            reader.find.side_effect = [(492, 449) if blank else None, None]
            draft = Draft(driver, reader)
            with patch.object(draft, "wait"):
                if title_ok and blank:
                    self.assertEqual(
                        draft.finish_caption("实测记录", "完整正文"), "review_required"
                    )
                    driver.text.assert_called_once_with("完整正文")
                else:
                    with self.assertRaises(Stop):
                        draft.finish_caption("实测记录", "完整正文")
                    driver.text.assert_not_called()

    def test_existing_draft_count_must_match(self):
        driver, reader = Mock(), Mock()
        reader.line_matches.return_value = False
        draft = Draft(driver, reader)
        with patch.object(draft, "wait"), self.assertRaises(Stop):
            draft.upload("sample.png", expected_drafts=1)
        driver.click.assert_not_called()
