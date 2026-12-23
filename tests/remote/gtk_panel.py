"""GTK challenge with no control metadata shared with the controller."""

import os
import secrets
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk

folder = Path(os.environ["RUN"])
token = str(100000 + secrets.randbelow(900000))
Gtk.Settings.get_default().set_property("gtk-cursor-blink", False)
win = Gtk.Window(title="Remote GTK console")
win.set_default_size(620, 440)
win.move(120, 90)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18)
box.set_border_width(45)
win.add(box)
info = Gtk.Label()
info.set_markup('<span size="x-large">Remote ticket</span>')
ticket = Gtk.Label()
ticket.set_markup(f'<span size="xx-large"><b>{token}</b></span>')
entry = Gtk.Entry()
if os.environ.get("PILOT_TEST_PREFILL") == "1":
    entry.set_text(token)
entry.get_accessible().set_name("Ticket number")
button = Gtk.Button(label="Verify")
status = Gtk.Label(label="Waiting")


def complete():
    if entry.get_text() == token:
        status.set_text("Verified")
        (folder / "receipt").write_text(token)
    else:
        status.set_text("Incorrect")


def verify(_):
    delay = os.environ.get("PILOT_TEST_DELAY_MS")
    if delay is None:
        complete()
        return
    with (folder / "submissions").open("a") as log:
        log.write("1\n")
    GLib.timeout_add(int(delay), complete)


button.connect("clicked", verify)
for child in (info, ticket, entry, button, status):
    box.add(child)


def inject():
    for name, fn in [
        ("move", lambda: win.move(280, 160)),
        ("disable", lambda: button.set_sensitive(False)),
        ("enable", lambda: button.set_sensitive(True)),
    ]:
        flag = folder / name
        if flag.exists():
            fn()
            flag.unlink()
    return True


GLib.timeout_add(50, inject)
win.show_all()
Gtk.main()
