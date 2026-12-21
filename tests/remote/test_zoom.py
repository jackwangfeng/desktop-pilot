"""Run with PYTHONPATH=scripts xvfb-run -a python3 -m unittest discover -s tests/remote -p test_zoom.py."""

import os
import unittest

from PIL import Image


@unittest.skipUnless(os.environ.get("DISPLAY"), "requires a Tk display")
class ZoomTest(unittest.TestCase):
    def setUp(self):
        import tkinter as tk

        from pilot_view import Viewer

        self.root = tk.Tk()
        self.addCleanup(self.root.destroy)
        self.events = []
        self.v = Viewer(
            self.root, self.events.append, lambda *args: self.events.append(args)
        )
        self.root.update()
        self.img = Image.new("RGB", (1240, 880), "white")
        self.img.putpixel((620, 440), (1, 2, 3))
        self.state = {
            "window": {"rect": [100, -50, 620, 440], "title": "Test", "xid": 12},
            "controls": [
                {
                    "id": "ok",
                    "rect": [410, 170, 20, 15],
                    "enabled": True,
                    "actions": ["invoke"],
                }
            ],
        }
        self.show()

    def show(self, kind="full", **extra):
        self.v.update_frame(
            self.img,
            self.state,
            {"bytes": 10, "kind": kind, "ms": 20, "seq": 3, **extra},
        )
        self.root.update()

    def event(self, which, x, y):
        self.v.c.event_generate(which, x=x, y=y)
        self.root.update()

    def click(self, x, y):
        self.event("<ButtonPress-1>", x, y)
        self.event("<ButtonRelease-1>", x, y)

    def pixel(self, x, y):
        return self.root.tk.call(str(self.v.photo), "get", x, y)

    def test_scale_click(self):
        for index, scale in enumerate([1, 2, 4]):
            self.root.event_generate(f"<F{index + 1}>")
            self.root.update()
            self.assertEqual(index, self.v.zoom)
            self.click(350 + 20 * scale, 380)
            self.click(350 + 20 * scale - 1, 380)
            self.assertEqual(self.events, [("ok", "invoke", None)])
            self.events.clear()
            if index:
                self.assertEqual(
                    self.pixel(310 + index - 1, 220 + index - 1), (1, 2, 3)
                )
                self.assertEqual(self.pixel(310 + index, 220 + index), (255, 255, 255))

    def test_pan_without_activation(self):
        self.v.set_zoom(2)
        self.event("<ButtonPress-1>", 350, 380)
        self.event("<B1-Motion>", 370, 400)
        self.event("<ButtonRelease-1>", 370, 400)
        self.show("same")
        self.click(350, 380)
        self.assertEqual(self.events, [])
        self.assertEqual(self.pixel(330, 240), (1, 2, 3))
        self.click(370, 400)
        self.assertEqual(self.events, [("ok", "invoke", None)])

    def test_preview_and_restore(self):
        self.event("<ButtonPress-1>", 350, 380)
        for kind in ("h264", "hevc", "same"):
            self.show(kind, lossless=False)
            self.click(350, 380)
            self.v.set_owner("ai")
        self.assertEqual(self.events, [])
        self.show("full", lossless=True)
        self.assertIn("RESTORED", self.v.c.itemcget(self.v.quality, "text"))
        self.click(350, 380)
        self.assertEqual(self.events, [("ok", "invoke", None)])

    def test_native_position(self):
        self.img = Image.new("RGB", (620, 440), "white")
        self.show()
        self.click(349, 380)
        self.click(350, 380)
        self.assertEqual(self.events, [("ok", "invoke", None)])
