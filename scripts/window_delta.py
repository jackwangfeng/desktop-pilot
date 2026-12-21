"""Lossless, single-window RGB updates over an ordered JSON stream."""

import base64
import ctypes as c
import hashlib
import io
from contextlib import contextmanager

from native_core import Core
from PIL import Image

MAX_BLOCKS = 32


def checked_size(width, height):
    if not (
        type(width) is int
        and type(height) is int
        and 0 < width <= 1600
        and 0 < height <= 1200
    ):
        raise ValueError("unsupported_window_size")
    return width, height


def png(image):
    buf = io.BytesIO()
    image.save(buf, format="PNG", compress_level=2)
    return buf.getvalue()


class Encoder:
    """Use the same lossless packet builder as the remote service."""

    def __init__(self):
        self.core = Core()
        self.seq = 0

    def encode(self, image, base):
        try:
            packet = self.core.process(
                {"op": "encode", "base": base, "codecs": []}, image
            )["video"]
        except BaseException:
            self.core.reset()
            raise
        self.seq = packet["seq"]
        return packet


class Decoder:
    def __init__(self):
        self.seq = None
        self.last = None

    def apply(self, packet):
        seq = packet["seq"]
        size = checked_size(*packet["size"])
        kind = packet["kind"]
        blocks = packet["blocks"]
        if type(seq) is not int or seq <= (self.seq or 0):
            raise ValueError("stale_sequence")
        if kind == "full":
            if packet["base"] is not None or len(blocks) != 1:
                raise ValueError("invalid_full")
            result = None
        else:
            if (
                self.last is None
                or packet["base"] != self.seq
                or seq != self.seq + 1
                or self.last.size != size
            ):
                raise ValueError("resync_required")
            if not (
                (kind == "same" and not blocks)
                or (kind == "patch" and 1 <= len(blocks) <= MAX_BLOCKS)
            ):
                raise ValueError("invalid_delta")
            result = self.last.copy()
        remaining = size[0] * size[1]
        for x, y, payload in blocks:
            with Image.open(
                io.BytesIO(base64.b64decode(payload, validate=True)), formats=["PNG"]
            ) as im:
                remaining -= im.width * im.height
                if (
                    im.mode != "RGB"
                    or remaining < 0
                    or x < 0
                    or y < 0
                    or x + im.width > size[0]
                    or y + im.height > size[1]
                ):
                    raise ValueError("invalid_block")
                if result is None:
                    if im.size != size:
                        raise ValueError("invalid_full")
                    result = im.copy()
                else:
                    result.paste(im, (x, y))
        if hashlib.sha256(result.tobytes()).hexdigest() != packet["sha256"]:
            raise ValueError("corrupt_frame")
        self.last = result
        self.seq = seq
        return result.copy()


class _XImage(c.Structure):
    _fields_ = (
        [(name, c.c_int) for name in ("width", "height", "xoffset", "format")]
        + [("data", c.c_void_p)]
        + [
            (name, c.c_int)
            for name in (
                "byte_order",
                "bitmap_unit",
                "bitmap_bit_order",
                "bitmap_pad",
                "depth",
                "stride",
                "bpp",
            )
        ]
    )


class WindowCapture:
    """Single-threaded X11 worker. Read only a redirected window's named pixmap."""

    def __init__(self, xid, *, damage=True):
        self.damage_enabled = False
        self.reads = 0
        self._cached = None
        self.xid = int(xid)
        if not 0 < self.xid <= 0xFFFFFFFF:
            raise ValueError("invalid_window")
        self.x = c.CDLL("libX11.so.6")
        self.composite = c.CDLL("libXcomposite.so.1")
        self.x.XOpenDisplay.restype = c.c_void_p
        self.x.XSetErrorHandler.restype = c.c_void_p
        self.x.XGetImage.restype = c.POINTER(_XImage)
        self.composite.XCompositeNameWindowPixmap.restype = c.c_ulong
        self.display = c.c_void_p(self.x.XOpenDisplay(None))
        if not self.display.value:
            raise RuntimeError("display_unavailable")
        try:
            with self._trap():
                a, b = c.c_int(), c.c_int()
                if not self.composite.XCompositeQueryVersion(
                    self.display, c.byref(a), c.byref(b)
                ) or (a.value, b.value) < (0, 2):
                    raise RuntimeError("composite_unavailable")
                self._geometry(self.xid)
                self.composite.XCompositeRedirectWindow(
                    self.display, c.c_ulong(self.xid), 0
                )
        except BaseException:
            self.close()
            raise

        if damage:
            try:
                with self._trap():
                    self._enable_damage()
            except (OSError, AttributeError, RuntimeError):
                # No library, unsupported extension, or a rejected subscription.
                self.damage_enabled = False

    def _enable_damage(self):
        self._damage = c.CDLL("libXdamage.so.1")
        self._damage.XDamageCreate.restype = c.c_ulong
        self._damage.XDamageSubtract.restype = None
        a, b = c.c_int(), c.c_int()
        if not self._damage.XDamageQueryExtension(self.display, c.byref(a), c.byref(b)):
            return
        if not self._damage.XDamageQueryVersion(self.display, c.byref(a), c.byref(b)):
            return
        # XDamageReportNonEmpty coalesces writes until XDamageSubtract.
        self._subscription = c.c_ulong(
            self._damage.XDamageCreate(self.display, c.c_ulong(self.xid), 3)
        )
        self.damage_enabled = bool(self._subscription)

    def _dirty(self):
        # This display connection is dedicated to this one window. Treat any
        # event (including lifecycle changes) as invalidation. The preceding
        # XGetGeometry round-trip also flushes notifications into Xlib.
        event = (c.c_long * 24)()  # XEvent.pad
        pending = self.x.XPending(self.display)
        for _ in range(pending):
            self.x.XNextEvent(self.display, c.byref(event))
        return pending > 0

    def close(self):
        if self.display:
            self.x.XCloseDisplay(self.display)
            self.display = None

    @contextmanager
    def _trap(self):
        if not self.display:
            raise RuntimeError("closed_capture")
        errors = []

        @c.CFUNCTYPE(c.c_int, c.c_void_p, c.c_void_p)
        def on_error(display, event):
            errors.append(True)
            return 0

        previous = self.x.XSetErrorHandler(on_error)
        try:
            yield
        finally:
            self.x.XSync(self.display, 0)
            self.x.XSetErrorHandler(c.c_void_p(previous))
        if errors:
            raise RuntimeError("window_unavailable")

    def _geometry(self, xid):
        root = c.c_ulong()
        x, y = c.c_int(), c.c_int()
        w, h, border, depth = (c.c_uint() for _ in range(4))
        outputs = [c.byref(v) for v in (root, x, y, w, h, border, depth)]
        if (
            not self.x.XGetGeometry(self.display, c.c_ulong(xid), *outputs)
            or xid == root.value
        ):
            raise RuntimeError("window_unavailable")
        if depth.value not in (24, 32) or border.value:
            raise RuntimeError("unsupported_x11_visual")
        return checked_size(w.value, h.value)

    def grab(self, force=False):
        try:
            return self._grab(force)
        except RuntimeError:
            if not self.damage_enabled:
                raise
            # A failed damage operation must never leave a stale cache usable.
            self.damage_enabled = False
            self._cached = None
            return self._grab(True)

    def _grab(self, force):
        with self._trap():
            pix = c.c_ulong(
                self.composite.XCompositeNameWindowPixmap(
                    self.display, c.c_ulong(self.xid)
                )
            )
            try:
                w, h = self._geometry(pix.value)
                if self.damage_enabled:
                    dirty = self._dirty()
                    if (
                        not force
                        and not dirty
                        and self._cached is not None
                        and self._cached.size == (w, h)
                    ):
                        return self._cached.copy()
                    # Clear BEFORE reading. Writes after the clear invalidate
                    # this read for the next poll, even during XGetImage.
                    self._cached = None
                    self._damage.XDamageSubtract(
                        self.display, self._subscription, c.c_ulong(0), c.c_ulong(0)
                    )
                ptr = self.x.XGetImage(self.display, pix, 0, 0, w, h, c.c_ulong(-1), 2)
                if not ptr:
                    raise RuntimeError("window_unavailable")
                try:
                    image = ptr.contents
                    if (
                        image.bpp != 32
                        or image.byte_order != 0
                        or image.stride != w * 4
                    ):
                        raise RuntimeError("unsupported_x11_layout")
                    self.reads += 1
                    result = Image.frombytes(
                        "RGB",
                        (w, h),
                        c.string_at(image.data, image.stride * h),
                        "raw",
                        "BGRX",
                    )
                    if self.damage_enabled:
                        self._cached = result.copy()
                    return result
                finally:
                    self.x.XDestroyImage(ptr)
            finally:
                self.x.XFreePixmap(self.display, pix)
