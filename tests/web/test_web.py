import base64
import io
import unittest

from PIL import Image, ImageDraw
from web_agent import mark, parse


class Controls(unittest.TestCase):
    def test_rows(self):
        image = Image.new("RGB", (520, 330), "white")
        draw = ImageDraw.Draw(image)
        for y in [40, 130, 220]:
            draw.rounded_rectangle(
                (80, y, 280, y + 44), radius=6, outline="black", width=2
            )
        buf = io.BytesIO()
        image.save(buf, format="PNG")
        _, points = mark(base64.b64encode(buf.getvalue()))
        self.assertEqual(len(points), 3)
        self.assertEqual(parse("click 2", points), ["click", 180, 152])

    def test_invalid(self):
        for line in (
            "click 0",
            "click 2",
            "click -1",
            "key ctrl+s",
            "type a\nb",
            "click 1 2",
        ):
            with self.assertRaises(ValueError):
                parse(line, [(55, 55)])
