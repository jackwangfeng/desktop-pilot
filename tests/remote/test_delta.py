import json
import os
import unittest

from PIL import Image
from window_delta import Decoder, Encoder, WindowCapture


class DeltaTest(unittest.TestCase):
    def setUp(self):
        self.enc = Encoder()
        self.dec = Decoder()
        self.frame = Image.new("RGB", (620, 440), "white")

    def send(self, kind):
        packet = json.loads(json.dumps(self.enc.encode(self.frame, self.dec.seq)))
        self.assertEqual(kind, packet["kind"])
        self.assertEqual(self.dec.apply(packet), self.frame)
        return packet

    def test_idle_and_multiple_changes(self):
        self.send("full")
        self.assertEqual(self.send("same")["blocks"], [])
        for x, y, color in (
            (0, 0, (255, 255, 254)),
            (619, 439, (254, 255, 255)),
            (10, 439, (255, 254, 255)),
        ):
            self.frame.putpixel((x, y), color)
        patch = self.send("patch")
        self.assertEqual(len(patch["blocks"]), 3)
        self.send("same")

    def test_full_on_resize_and_dense_changes(self):
        self.send("full")
        self.frame = Image.new("RGB", (100, 100), "black")
        self.send("full")
        self.frame.paste("white", (0, 0, 100, 100))
        self.send("full")

    def test_drop_recovery(self):
        self.send("full")
        self.enc.encode(self.frame, self.dec.seq)
        with self.assertRaisesRegex(ValueError, "resync_required"):
            self.dec.apply(self.enc.encode(self.frame, self.enc.seq))
        self.send("full")
        self.send("same")

    def test_invalid_patch_keeps_previous_frame(self):
        self.send("full")
        self.frame.putpixel((15, 21), (0, 0, 0))
        pkt = self.enc.encode(self.frame, self.dec.seq)
        pkt["blocks"][0][0] = -1
        with self.assertRaisesRegex(ValueError, "invalid_block"):
            self.dec.apply(pkt)
        pkt["blocks"][0][0] = 16
        with self.assertRaisesRegex(ValueError, "corrupt_frame"):
            self.dec.apply(pkt)
        self.assertEqual(self.dec.seq, 1)
        self.assertEqual(self.dec.last.getpixel((16, 21)), (255, 255, 255))
        self.send("full")


@unittest.skipUnless(
    os.getenv("TEST_XVFB_DELTA") == "1", "Run under xvfb-run with TEST_XVFB_DELTA=1"
)
class CaptureTest(unittest.TestCase):
    def test_occlusion_and_movement(self):
        import tkinter as tk

        root = tk.Tk()
        self.addCleanup(root.destroy)
        root.geometry("620x440+70+70")
        root.configure(bg="red")
        root.update()
        cap = WindowCapture(root.winfo_id())
        self.addCleanup(cap.close)
        red = Image.new("RGB", (620, 440), "red")
        self.assertEqual(cap.grab(), red)
        cover = tk.Toplevel()
        cover.geometry("620x440+70+70")
        cover.configure(bg="blue")
        cover.update()
        self.assertEqual(cap.grab(), red)
        root.geometry("620x440+140+140")
        root.update()
        self.assertEqual(cap.grab(), red)
        root.configure(bg="yellow")
        root.update()
        self.assertEqual(cap.grab(), Image.new("RGB", (620, 440), "yellow"))

    def test_damage_cache_and_force(self):
        import tkinter as tk

        root = tk.Tk()
        self.addCleanup(root.destroy)
        root.configure(bg="red")
        root.geometry("160x100")
        root.update()
        cap = WindowCapture(root.winfo_id())
        self.addCleanup(cap.close)
        self.assertTrue(cap.damage_enabled)
        first = cap.grab()
        first.putpixel((20, 20), (1, 1, 1))
        for _ in range(10):
            self.assertEqual(cap.grab().getpixel((20, 20)), (255, 0, 0))
        self.assertEqual(cap.reads, 1)
        cap.grab(force=True)
        self.assertEqual(cap.reads, 2)
        for i in range(1, 30):
            root.configure(bg=f"#{i:02x}0101")
            root.update()
            self.assertEqual(cap.grab().getpixel((20, 20)), (i, 1, 1))
        root.geometry("200x180")
        root.update()
        self.assertEqual(cap.grab().size, (200, 180))

    def test_no_damage_fallback(self):
        import tkinter as tk

        root = tk.Tk()
        self.addCleanup(root.destroy)
        root.update()
        cap = WindowCapture(root.winfo_id(), damage=False)
        self.addCleanup(cap.close)
        self.assertFalse(cap.damage_enabled)
        self.assertEqual(cap.grab(), cap.grab())
        self.assertEqual(cap.reads, 2)

    def test_destroyed_window(self):
        import tkinter as tk

        root = tk.Tk()
        root.update()
        cap = WindowCapture(root.winfo_id())
        self.addCleanup(cap.close)
        cap.grab()
        root.destroy()
        with self.assertRaises(RuntimeError):
            cap.grab()
