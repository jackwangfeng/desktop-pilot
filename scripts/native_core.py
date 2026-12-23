"""Thin FFI for the ordered pilot-core stream and action gate."""

import ctypes as c
import json
import threading
import weakref
from contextlib import contextmanager
from functools import cache
from pathlib import Path


@cache
def _library():
    default = Path(__file__).resolve().parents[1] / "target/release/libpilot_core.so"
    try:
        lib = c.CDLL(str(default))
    except OSError as error:
        raise RuntimeError(
            "Could not load pilot-core. Run cargo build -p pilot-core --release --locked"
        ) from error
    ptr = c.c_void_p
    for name, args, result in (
        ("dp_new", [c.c_int32], ptr),
        ("dp_free", [ptr], None),
        ("dp_direct_start", [c.c_char_p, c.c_char_p], ptr),
        ("dp_direct_start_ai_desktop", [c.c_char_p, c.c_char_p, c.c_int32], ptr),
        ("dp_direct_start_ai", [c.c_char_p, c.c_char_p, c.c_int32], ptr),
        ("dp_direct_active", [ptr], c.c_int32),
        ("dp_direct_uri", [ptr], ptr),
        ("dp_direct_stop", [ptr], None),
        ("dp_reset", [ptr], None),
        ("dp_process", [ptr, c.c_char_p, c.c_char_p, c.c_size_t, ptr, ptr], ptr),
        ("dp_release", [ptr], None),
    ):
        func = getattr(lib, name)
        func.argtypes = args
        func.restype = result
    return lib


class Core:
    def __init__(self, writable=False):
        self.lib = _library()
        self.lock = threading.Lock()
        self.ptr = self.lib.dp_new(int(writable))
        if not self.ptr:
            raise RuntimeError("pilot-core allocation failed")
        weakref.finalize(self, self.lib.dp_free, self.ptr)

    def reset(self):
        with self.lock:
            self.lib.dp_reset(self.ptr)

    def process(self, request, image=None, **fields):
        rgb = None
        if image is not None:
            if image.mode != "RGB":
                raise ValueError("expected_rgb")
            fields.update(width=image.width, height=image.height)
            rgb = image.tobytes()
        fields["request"] = request
        payload = json.dumps(
            fields, ensure_ascii=False, allow_nan=False, separators=(",", ":")
        ).encode()
        # Keep both byte strings alive through dp_process. RGB may contain NUL.
        with self.lock:
            reply = self.lib.dp_process(
                self.ptr, payload, rgb, len(rgb) if rgb is not None else 0, None, None
            )
            if not reply:
                raise RuntimeError("pilot-core returned no response")
            try:
                result = json.loads(c.string_at(reply))
            finally:
                self.lib.dp_release(reply)
        if not result["ok"]:
            raise ValueError(result["error"])
        return result

@contextmanager
def direct_view(socket_path, bind, *, ai=False, writable=False, desktop=False):
    """Publish an explicitly selected window with a dedicated invitation."""
    lib = _library()
    args = str(socket_path).encode(), bind.encode()
    start_ai = lib.dp_direct_start_ai_desktop if desktop else lib.dp_direct_start_ai
    listener = start_ai(*args, writable) if ai else lib.dp_direct_start(*args)
    if not listener:
        raise ValueError("cannot start sharing on this private IPv4 interface")
    try:
        ptr = lib.dp_direct_uri(listener)
        if not ptr:
            raise RuntimeError("invitation unavailable")
        try:
            invitation = c.string_at(ptr).decode()
        finally:
            lib.dp_release(ptr)
        yield invitation, lambda: bool(lib.dp_direct_active(listener))
    finally:
        lib.dp_direct_stop(listener)
