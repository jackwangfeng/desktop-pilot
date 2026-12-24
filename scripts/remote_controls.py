"""Window-scoped AT-SPI bridge. Run in the target desktop session via SSH stdio."""

import argparse
import json
import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

import gi
from native_core import Core, direct_view
import field_checks

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi as A
from gi.repository import GLib


def command(*argv):
    return subprocess.check_output(argv, text=True, timeout=3).rstrip("\n")


def window(wid):
    geometry = dict(
        line.split("=", 1)
        for line in command("xdotool", "getwindowgeometry", "--shell", wid).splitlines()
    )
    return {
        "xid": int(wid),
        "pid": int(command("xdotool", "getwindowpid", wid)),
        "title": command("xdotool", "getwindowname", wid),
        "rect": [int(geometry[k]) for k in ("X", "Y", "WIDTH", "HEIGHT")],
        "screen": int(geometry["SCREEN"]),
    }


def rect(node):
    r = node.get_extents(A.CoordType.SCREEN)
    return [r.x, r.y, r.width, r.height]


def children(node):
    count = node.get_child_count()
    if not 0 <= count <= 512:
        raise ValueError("tree_limit")
    for i in range(count):
        child = node.get_child_at_index(i)
        if child is not None:
            yield child


def states(node):
    return {s.value_nick for s in node.get_state_set().get_states()}


def identity(n):
    return n.app.bus_name + n.path


def find_root(w):
    matches = []
    for app in children(A.get_desktop(0)):
        if app.get_process_id() != w["pid"]:
            continue
        for n in children(app):
            n.clear_cache()
            if (
                n.get_name() == w["title"]
                and n.get_component_iface()
                and rect(n) == w["rect"]
                and "showing" in states(n)
            ):
                matches.append(n)
    if len(matches) != 1:
        raise ValueError("window_unavailable")
    return matches[0]


def collect(root):
    """Preorder rows keep AT-SPI object identities across moves and sibling edits."""
    items = []
    nodes = {}
    stack = [(root, None, 0, 0)]
    count = 0
    bounds = rect(root)
    while stack:
        n, parent, index, depth = stack.pop()
        count += 1
        if count > 512 or depth > 24:
            raise ValueError("tree_limit")
        if n.app.bus_name != root.app.bus_name:
            continue
        n.clear_cache()
        role = n.get_role()
        flags = states(n)
        if role == A.Role.PASSWORD_TEXT or "showing" not in flags or "defunct" in flags:
            continue
        if parent is not None and role in (A.Role.FRAME, A.Role.WINDOW, A.Role.DIALOG):
            continue
        key = identity(n)
        if key in nodes:
            raise ValueError("ambiguous_control")
        nodes[key] = n
        box = rect(n) if n.get_component_iface() else [0, 0, 0, 0]
        x, y, w, h = box
        left, top, width, height = bounds
        inside = (
            w > 0
            and h > 0
            and left <= x
            and top <= y
            and x + w <= left + width
            and y + h <= top + height
        )
        enabled = {"enabled", "sensitive"} <= flags
        ops = []
        if enabled and inside:
            if (
                role in (A.Role.TEXT, A.Role.ENTRY)
                and "editable" in flags
                and n.get_editable_text_iface()
            ):
                ops.append("set_text")
            if (
                role
                in (
                    A.Role.PUSH_BUTTON,
                    A.Role.CHECK_BOX,
                    A.Role.RADIO_BUTTON,
                    A.Role.LINK,
                )
                and n.get_action_iface()
                and n.get_n_actions() == 1
            ):
                ops.append("invoke")
        # Only a presence bit for ordinary editable fields. Do not fetch text.
        hint = {}
        if "set_text" in ops and n.get_text_iface():
            try:
                length = n.get_character_count()
                if length >= 0:
                    hint["empty"] = length == 0
            except GLib.Error:
                pass
        descendants = []
        # Never export the input value or descend into a text editor's contents.
        if role not in (A.Role.TEXT, A.Role.ENTRY):
            for i, child in enumerate(children(n)):
                if count + len(stack) + len(descendants) >= 512:
                    raise ValueError("tree_limit")
                descendants.append((child, key, i, depth + 1))
        stack.extend(reversed(descendants))
        items.append(
            {
                **hint,
                "id": key,
                "parent": parent,
                "index": index,
                "depth": depth,
                "container": bool(descendants),
                "role": role.value_nick if parent is not None else "window",
                "name": (n.get_name() or "")[:256],
                "rect": box,
                "enabled": enabled,
                "focused": "focused" in flags,
                "checked": "checked" in flags,
                "actions": ops,
            }
        )
    return items, nodes


WINDOW_OPS = ("list_windows", "select_window", "focus_window")


def resolve(wid):
    info = window(wid)
    root = find_root(info)
    info["object"] = identity(root)
    return info, root


def pin(info):
    return info["pid"], info["title"], info["object"]


class Bridge:
    def __init__(self, wid, title, allow, desktop=False, checks=None):
        self.checks = checks
        self.expected = {}
        self.wid = str(wid)
        self.allow = allow
        self.desktop = desktop
        self.advertised = {}
        self.core = Core(allow)
        w, _ = resolve(self.wid)
        if w["title"] != title:
            raise ValueError("title_mismatch")
        self.pin = pin(w)

    def current(self):
        w, root = resolve(self.wid)
        if pin(w) != self.pin:
            raise ValueError("window_changed")
        return w, root

    def windows(self):
        self.advertised.clear()
        if self.desktop:
            entries = []
            candidates = command(
                "xdotool", "search", "--onlyvisible", "--name", ".+"
            ).splitlines()
            for wid in candidates[:128]:
                try:
                    w, _ = resolve(wid)
                except (ValueError, GLib.Error, subprocess.SubprocessError):
                    # Skip windows with no AT-SPI root or no unique X11 match.
                    continue
                width, height = w["rect"][2:]
                if 0 < width <= 1600 and 0 < height <= 1200:
                    entries.append(w)
                    self.advertised[w["xid"]] = pin(w)
        else:
            entries = [self.current()[0]]
        return {
            "ok": True,
            "windows": entries,
            "selected": int(self.wid),
            "scope": "desktop" if self.desktop else "single",
            "writable": self.allow,
        }

    def window_request(self, req, switch=None):
        if req["op"] == "list_windows":
            return self.windows()
        # Discard both image/control baselines and the last action lease, even on refusal.
        self.core = Core(self.allow)
        if req["op"] == "select_window":
            xid = req.get("xid")
            if type(xid) is not int or not 0 < xid <= 0xFFFFFFFF:
                raise ValueError("invalid_window")
            if self.desktop:
                if xid not in self.advertised:
                    raise ValueError("window_not_listed")
                expected = self.advertised[xid]
            elif xid == int(self.wid):
                expected = self.pin
            else:
                raise ValueError("outside_scope")
            info, _ = resolve(str(xid))
            if pin(info) != expected:
                raise ValueError("window_changed")
            if not (0 < info["rect"][2] <= 1600 and 0 < info["rect"][3] <= 1200):
                raise ValueError("unsupported_window_size")
            if switch:
                switch(xid)
            self.wid, self.pin = str(xid), expected
        elif req["op"] == "focus_window":
            if not self.allow:
                raise ValueError("read_only")
            self.current()
            command(
                "xdotool", "windowraise", self.wid, "windowfocus", "--sync", self.wid
            )
            if command("xdotool", "getwindowfocus", "-f") != self.wid:
                raise ValueError("focus_lost")
            info, _ = self.current()
        else:
            raise ValueError("invalid_action")
        return {"ok": True, "window": info}

    def snapshot(self):
        w, root = self.current()
        controls, nodes = collect(root)
        if self.checks:
            self.expected = field_checks.resolve(self.checks, controls, nodes, A.Text.get_text)
        if rect(root) != w["rect"]:
            raise ValueError("window_moved")
        return {"window": w, "controls": controls}, nodes

    def handle(self, req):
        try:
            op = req.get("op")
            if op in WINDOW_OPS:
                return self.window_request(req)
            if op not in ("observe", "invoke", "set_text"):
                raise ValueError("invalid_action")
            data, nodes = self.snapshot()
            result = self.core.process(req, state=data)
            if op == "observe":
                return result
            return self.execute(result, nodes)
        except BaseException:
            self.core.reset()
            raise

    def execute(self, result, nodes):
        if result.get("execute") is not True or result.get("id") not in nodes:
            raise ValueError("invalid_action")
        if self.checks:
            field_checks.check_write(result, self.expected, nodes, A.Text.get_text)
        node = nodes[result["id"]]
        if result["op"] == "set_text":
            ok = node.set_text_contents(result["value"])
        elif result["op"] == "invoke":
            ok = node.do_action(0)
        else:
            raise ValueError("invalid_action")
        return {"ok": True} if ok else {"ok": False, "error": "action_failed"}


def serve(bridge, reader, writer):
    while line := reader.readline(8193):
        if len(line) > 8192 or not line.endswith(b"\n"):
            return
        try:
            req = json.loads(line)
            if not isinstance(req, dict):
                raise TypeError("bad_request")
            result = bridge.handle(req)
        except ValueError as exc:
            bridge.core.reset()
            result = {"ok": False, "error": str(exc)}
        except (
            TypeError,
            GLib.Error,
            OSError,
            subprocess.SubprocessError,
            RuntimeError,
        ):
            bridge.core.reset()
            result = {"ok": False, "error": "target_unavailable"}
        writer.write(
            json.dumps(result, ensure_ascii=False, separators=(",", ":")).encode()
            + b"\n"
        )
        writer.flush()


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("xid", type=int)
    p.add_argument("title")
    p.add_argument("--allow-actions", action="store_true")
    p.add_argument(
        "--live", action="store_true", help="also expose pixels from this X11 window"
    )
    p.add_argument(
        "--desktop",
        action="store_true",
        help="permit enumeration and selection of other accessible windows on this X11 display",
    )
    p.add_argument("--socket", type=Path)
    p.add_argument("--field-checks", type=Path)
    p.add_argument("--direct", metavar="PRIVATE_IP",
                   help="share this window read-only over TLS and print a private invitation")
    p.add_argument("--direct-ai", metavar="PRIVATE_IP",
                   help="issue a 15-minute AI invitation, read-only unless --allow-actions")
    p.add_argument("--ai-visible-windows", action="store_true",
                   help="explicitly include all eligible visible windows and titles, including newly opened windows, in --direct-ai")
    a = p.parse_args()
    if a.ai_visible_windows and not a.direct_ai:
        p.error("--ai-visible-windows requires --direct-ai")
    if a.direct_ai is not None:
        if not a.direct_ai or a.desktop or a.socket or a.direct is not None:
            p.error("--direct-ai requires one window and manages its own socket")
        a.live = True
    if a.direct is not None:
        if not a.direct or a.allow_actions or a.desktop or a.socket:
            p.error("--direct requires one read-only window and manages its own socket")
        a.live = True
    checks = None
    if a.field_checks:
        if not a.socket or a.desktop or a.direct or a.direct_ai or not a.allow_actions:
            p.error("--field-checks requires a single writable window and --socket")
        checks = field_checks.validate(json.loads(a.field_checks.read_text(encoding="utf-8")))
    bridge = Bridge(str(a.xid), a.title, a.allow_actions, desktop=a.desktop or a.ai_visible_windows, checks=checks)
    if a.live:
        from live_channel import LiveBridge
        from window_delta import WindowCapture

        bridge = LiveBridge(bridge, WindowCapture(a.xid))
    if a.direct or a.direct_ai:
        with tempfile.TemporaryDirectory(prefix="pilot-") as folder:
            path = Path(folder) / "live.sock"
            with socket.socket(socket.AF_UNIX) as sock:
                sock.bind(str(path))
                sock.listen(1)
                sock.settimeout(0.5)
                with direct_view(path, a.direct or a.direct_ai, ai=bool(a.direct_ai),
                                 writable=a.allow_actions, desktop=a.ai_visible_windows) as (invitation, active):
                    print(invitation, flush=True)
                    try:
                        while active():
                            try:
                                conn, _ = sock.accept()
                            except TimeoutError:
                                continue
                            bridge.core.reset()
                            try:
                                with conn, conn.makefile("rwb") as stream:
                                    serve(bridge, stream, stream)
                            except (BrokenPipeError, ConnectionResetError):
                                pass
                    except KeyboardInterrupt:
                        pass
    elif not a.socket:
        serve(bridge, sys.stdin.buffer, sys.stdout.buffer)
    else:
        parent = a.socket.parent.stat()
        if parent.st_uid != os.getuid() or parent.st_mode & 0o077:
            raise PermissionError("private directory required")
        os.umask(0o077)
        with socket.socket(socket.AF_UNIX) as sock:
            sock.bind(str(a.socket))
            try:
                sock.listen(1)
                conn, _ = sock.accept()
                with conn, conn.makefile("rwb") as stream:
                    serve(bridge, stream, stream)
            finally:
                a.socket.unlink(missing_ok=True)
