"""Short single-line draft rehearsal. No publish operation or general click API."""

import io
import json
import os
import re
import select
import struct
import subprocess
import time
from pathlib import Path

WATCH = Path(__file__).resolve().parents[2] / "target/release/examples/ocr_watch"
HEADER = ((102, 116, 260, 178), "创作服务平台")
UPLOAD = ((948, 576, 1044, 607), "上传图片")
PICKER = ((1227, 691, 1301, 720), "取消")
EDITOR = ((451, 190, 540, 236), "图片编辑")
TITLE = ((453, 386, 525, 426), "填写标题")
BODY = ((450, 429, 523, 470), "输入正文")
TAB = ((385, 187, 482, 246), "上传图文")
EMPTY = ((1781, 193, 1871, 243), "草稿箱(0)")
SETTINGS = ((451, 186, 554, 240), "内容设置")


def is_selection(pixel):
    r, g, b = pixel[:3]
    return r < 35 and 60 < g < 150 and b > 180


class Stop(RuntimeError):
    pass


class Reader:
    def __init__(self):
        self.calls = self.hits = self.us = 0
        self.workers = {}
        self.cache = {}
        self.last_title = None

    def close(self):
        for proc in self.workers.values():
            proc.stdin.close()
            try:
                proc.wait(timeout=1)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            proc.stdout.close()
        self.workers.clear()
        self.cache.clear()

    def title_matches(self, im, title):
        return self.line_matches(im, (450, 381, 880, 425), title)

    def line_matches(self, im, box, title):
        if im.size != (1920, 1080):
            raise Stop("unexpected screen dimensions")
        crop = im.crop(box)
        key = (box, crop.tobytes())
        if self.last_title is None or self.last_title[0] != key:
            stream = io.BytesIO()
            crop.resize((crop.width * 3, crop.height * 3), 3).save(stream, format="PNG")
            start = time.monotonic()
            result = subprocess.run(
                ["tesseract", "stdin", "stdout", "-l", "chi_sim", "--psm", "7"],
                input=stream.getvalue(),
                capture_output=True,
                timeout=3,
                check=True,
            )
            self.calls += 1
            self.us += round((time.monotonic() - start) * 1e6)
            self.last_title = (key, "".join(result.stdout.decode().split()))
        return self.last_title[1] == title

    def find(self, im, spec):
        box, label, *language = spec
        if im.size != (1920, 1080):
            raise Stop("unexpected screen dimensions")
        x, y, r, b = box
        lang = language[0] if language else "chi_sim"
        crop = im.crop(box).convert("RGB")
        # Chrome darkens the red button under the pointer. Keep the same
        # confidence threshold while increasing contrast for this variant.
        red, green, _ = crop.getpixel((1, 1))
        if spec == UPLOAD and red < 245 and red > 170 and green < 35:
            crop = (
                crop.convert("L").point(lambda v: 255 if v < 155 else 0).convert("RGB")
            )
        rgb = crop.tobytes()
        if spec in self.cache and self.cache[spec][0] == rgb:
            self.hits += 1
            return self.cache[spec][1]
        if lang not in self.workers:
            self.workers[lang] = subprocess.Popen(
                [WATCH, "--regions"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                env=dict(os.environ, OMP_THREAD_LIMIT="1", PILOT_OCR_LANG=lang),
            )
        p = self.workers[lang]
        raw = label.encode()
        p.stdin.write(struct.pack(">HHH", r - x, b - y, len(raw)) + raw + rgb)
        p.stdin.flush()
        if not select.select([p.stdout], [], [], 3)[0]:
            raise Stop("OCR timed out")
        data = json.loads(p.stdout.readline())
        self.calls += 1
        self.us += data["us"]
        self.cache[spec] = (rgb, None)
        if data["hit"] is None:
            return None
        a, c = data["hit"]["center"]
        if not (0 <= a < r - x and 0 <= c < b - y):
            raise Stop("out of bounds")
        self.cache[spec] = (rgb, (x + a, y + c))
        return x + a, y + c


class Draft:
    """Driver methods must check foreground tab identity before every capture/action."""

    def __init__(self, driver, reader):
        self.driver = driver
        self.reader = reader

    def wait(self, *specs, timeout=5):
        deadline = time.monotonic() + timeout
        prev = None
        while time.monotonic() < deadline:
            im = self.driver.capture()
            points = tuple(self.reader.find(im, s) for s in specs)
            if all(points) and points == prev:
                return points[-1]
            prev = points
            time.sleep(0.012)
        raise Stop("screen did not match, no retry of input")

    def wait_suggestion(self):
        # macOS Go to Folder: the selected suggestion spans the dialog width.
        # Verify the actual file in the next state before allowing an upload.
        deadline = time.monotonic() + 3
        prev = None
        while time.monotonic() < deadline:
            im = self.driver.capture()
            if im.size != (1920, 1080):
                raise Stop("unexpected screen dimensions")
            for y in range(370, 542, 2):
                if all(
                    is_selection(im.getpixel((x, y))) for x in (754, 974, 1060, 1150)
                ):
                    line = (y, im.crop((741, y, 1177, y + 18)).tobytes())
                    if line == prev:
                        return
                    prev = line
                    break
            else:
                prev = None
            time.sleep(0.015)
        raise Stop("path selection not ready")

    def upload(self, filename, expected_drafts=0):
        if not re.fullmatch(r"[a-z0-9][a-z0-9-]{1,16}\.png", filename):
            raise Stop("expected short PNG basename")
        if expected_drafts:
            if not 1 <= expected_drafts < 100:
                raise Stop("unexpected draft count")
            self.wait(HEADER, TAB, UPLOAD)
            im = self.driver.capture()
            point = self.reader.find(im, UPLOAD)
            if not point or not self.reader.line_matches(
                im, (1786, 200, 1864, 238), f"草稿箱({expected_drafts})"
            ):
                raise Stop("draft count changed")
            self.driver.click(point)
        else:
            self.driver.click(self.wait(HEADER, TAB, EMPTY, UPLOAD))
        self.wait(PICKER, ((681, 688, 779, 725), "显示选项"))
        self.driver.text("/")
        time.sleep(0.16)
        self.driver.text("tmp/" + filename)
        self.wait_suggestion()
        # Go to the file, then verify the preview in the native chooser.
        self.driver.accept_path()
        self.wait(PICKER, ((1164, 576, 1372, 600), filename, "eng"))
        self.driver.accept_path()
        for _ in range(20):
            im = self.driver.capture()
            if self.reader.find(im, HEADER):
                if self.reader.find(im, EDITOR):
                    break
                if self.reader.find(im, SETTINGS):
                    self.driver.scroll_top()
                    break
            time.sleep(0.035)
        self.wait(HEADER, EDITOR, BODY, TITLE)

    @staticmethod
    def validate_caption(title, body):
        if not isinstance(title, str) or not re.fullmatch(r"[一-鿿]{2,16}", title):
            raise Stop("expected a short Chinese title")
        if (
            not isinstance(body, str)
            or not 2 <= len(body.strip()) <= len(body) <= 200
            or not body.isprintable()
            or any(ord(c) > 65535 for c in body)
        ):
            raise Stop(
                "expected a single printable caption of up to 200 BMP characters"
            )

    def fill_for_review(self, title, body):
        self.validate_caption(title, body)
        self.driver.click(self.wait(HEADER, EDITOR, BODY, TITLE))
        self.driver.text(title)
        self.driver.click(self.wait(HEADER, EDITOR))
        return self.finish_caption(title, body)

    def finish_caption(self, title, body):
        self.validate_caption(title, body)
        self.wait(HEADER, EDITOR, BODY)
        im = self.driver.capture()
        target = self.reader.find(im, BODY)
        if not target or not self.reader.title_matches(im, title):
            raise Stop("unexpected title or occupied body")
        self.driver.click(target)
        self.driver.text(body)
        self.wait(HEADER, EDITOR)
        im = self.driver.capture()
        if self.reader.find(im, BODY) or not self.reader.title_matches(im, title):
            raise Stop("check editor after input")
        return "review_required"

    def fill(self, title, body):
        if not all(re.fullmatch(r"[一-鿿]{2,16}", text) for text in (title, body)):
            raise Stop("this profile expects two short Chinese lines")
        written = ((450, 381, 880, 425), title)
        content = ((450, 427, 960, 473), body)
        self.driver.click(self.wait(HEADER, EDITOR, BODY, TITLE))
        self.driver.text(title)
        self.driver.click(self.wait(HEADER, EDITOR))  # defocus caret before OCR
        self.driver.click(self.wait(HEADER, EDITOR, written, BODY))
        self.driver.text(body)
        self.driver.click(self.wait(HEADER, EDITOR))
        self.wait(HEADER, EDITOR, written, content)
        return "draft_verified"
