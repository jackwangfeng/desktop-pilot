"""Run under a private Xvfb and D-Bus session from the repository root."""

import json
import os
import re
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path


def receiver():
    import gi

    gi.require_version("Gtk", "3.0")
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf, GLib, Gtk

    Gtk.Settings.get_default().set_property("gtk-cursor-blink", False)
    win = Gtk.Window(title="Ticket inbox")
    win.set_default_size(460, 300)
    win.move(800, 120)
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=22)
    box.set_border_width(40)
    win.add(box)
    entry = Gtk.Entry()
    entry.get_accessible().set_name("Incoming ticket")
    submit = Gtk.Button(label="Store ticket")
    status = Gtk.Label(label="Empty")

    # One raster image has no accessible child for the moving marker.
    canvas = Gtk.Image()
    canvas.get_accessible().set_name("Receipt image")

    def draw(x):
        rgb = bytearray(380 * 32 * 3)
        for y in range(32):
            for dx in range(32):
                first = 3 * (380 * y + x + dx)
                rgb[first:first+3] = bytes([dx * 8, y * 8, 255 - dx * 8])
        canvas.set_from_pixbuf(GdkPixbuf.Pixbuf.new_from_bytes(
            GLib.Bytes.new(bytes(rgb)), GdkPixbuf.Colorspace.RGB, False, 8, 380, 32, 380 * 3))

    draw(0)

    def store(_):
        number = entry.get_text()
        if re.fullmatch(r"[0-9]{6}", number):
            with (Path(os.environ["RUN"]) / "inbox").open("a") as receipt:
                print(number, file=receipt)
            status.set_text("Stored " + number)
            draw(320)

    if os.environ.get("PILOT_TEST_DELAY_RECEIPT") == "1":
        submit.connect("clicked", lambda widget: GLib.timeout_add(600, store, widget))
    else:
        submit.connect("clicked", store)
    for widget in (entry, submit, status, canvas):
        box.add(widget)
    win.show_all()
    Gtk.main()


def run(ip, missing_confirmation=False):
    with tempfile.TemporaryDirectory() as folder, ExitStack() as stack:
        def launch(*args):
            child = stack.enter_context(sp.Popen(
                args, stdin=sp.PIPE, stdout=sp.PIPE, text=True,
                env=dict(os.environ, RUN=folder)))
            stack.callback(child.terminate)
            return child

        def share(app, title, writable=False):
            xid = sp.check_output(["xdotool", "search", "--sync", "--onlyvisible",
                                   "--pid", str(app.pid)], timeout=6, text=True).splitlines()[0]
            time.sleep(.4)
            host = launch(sys.executable, "scripts/remote_controls.py", xid,
                          title, "--direct-ai", ip, *(["--allow-actions"] if writable else []))
            invitation = host.stdout.readline().strip()
            assert invitation.startswith("pilot+ai://")
            return invitation

        source = share(launch(sys.executable, "tests/remote/gtk_panel.py"), "Remote GTK console")
        inbox = share(launch(sys.executable, __file__, "receiver"), "Ticket inbox", True)
        cli = launch("target/release/pilot-cli", "--invites-stdin", "session")
        print(json.dumps([dict(target="source", invite=source),
                          dict(target="inbox", invite=inbox)]), file=cli.stdin)

        def call(target, op, expected=None, **args):
            print(json.dumps(dict(target=target, op=op, **args)), file=cli.stdin, flush=True)
            reply = json.loads(cli.stdout.readline())
            assert reply["target"] == target
            assert reply["ok"] == (expected is None) and reply.get("error") == expected, (
                target, op, reply.get("error"))
            return reply

        rows = call("source", "observe")["controls"]
        assert not any(c["actions"] for c in rows)
        number, = [c["name"] for c in rows if re.fullmatch(r"[0-9]{6}", c["name"])]
        field = call("inbox", "wait_for", name="Incoming ticket")
        call("source", "observe")
        call("inbox", "set_text", expected="expired_frame",
             frame=field["frame"], id=field["control"]["id"], value=number)
        field = call("inbox", "wait_for", name="Incoming ticket")
        call("inbox", "set_text", frame=field["frame"], id=field["control"]["id"], value=number)
        view = call("inbox", "observe", image=True)
        assert view["png_base64"]
        controls = view["controls"]
        button, = [c for c in controls if c["name"] == "Store ticket"]
        image, = [c for c in controls if c["name"] == "Receipt image"]
        x, y, w, h = image["rect"]
        assert not image["actions"] and (w, h) == (380, 32)
        if missing_confirmation:
            reply = call("inbox", "act_and_wait", expected="wait_timeout",
                         action="invoke", frame=view["frame"], id=button["id"],
                         expect={"name": "Missing receipt", "timeout_ms": 450})
            assert reply["acknowledged"] and not reply["verified"]
            # Reusing the same request must never invoke the button twice.
            call("inbox", "act_and_wait", expected="expired_frame",
                 action="invoke", frame=view["frame"], id=button["id"],
                 expect={"name": "Missing receipt", "timeout_ms": 450})
        else:
            call("inbox", "invoke", frame=view["frame"], id=button["id"])
            # Let GTK paint before checking the next frame. Verify the actual
            # receipt independently below, even when the pixels match.
            time.sleep(.15)
            found = call("inbox", "locate", template=[x,y,32,32], region="right",
                         base=view["stats"]["seq"])
            assert found["rect"] == [x + 320, y, 32, 32] and "frame" not in found
        call("inbox", "wait_for", name="Stored " + number)
        call("inbox", "disconnect")
        call("inbox", "observe", expected="target_closed")
        call("source", "observe")
        assert (Path(folder) / "inbox").read_text().splitlines() == [number]
        if missing_confirmation:
            print("Timeout after acknowledged write. Replay rejected. One matching receipt.")
            return
        print("Two GTK apps OK. Read-only source, stale frame rejected, image moved 320 px, one verified receipt.")


if __name__ == "__main__":
    if sys.argv[1] == "receiver":
        receiver()
    else:
        run(sys.argv[1], "--missing-confirmation" in sys.argv[2:])
