"""Synthetic GTK chat. No networking. All clicks append a local receipt."""

import os
import sys
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk

title, initial, log, margin = sys.argv[1:]
Gtk.Settings.get_default().set_property("gtk-cursor-blink", False)
win = Gtk.Window(title="Offline chat")
win.set_default_size(650, 380)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=18)
box.set_border_width(int(margin))
win.add(box)
head = Gtk.Label()
head.set_markup(f'<span size="xx-large"><b>{title}</b></span>')
box.pack_start(head, False, False, 0)
status = Gtk.Label(label="Offline test")
box.pack_start(status, True, True, 0)
field = Gtk.Entry()
field.get_accessible().set_name("Draft")
field.set_text(initial)
field.set_size_request(-1, 60)
box.pack_start(field, False, False, 0)
button_type = (
    Gtk.CheckButton if os.environ.get("PILOT_ALT_BUTTON") == "1" else Gtk.Button
)
button = button_type(label="Send")
box.pack_start(button, False, False, 0)


def submit(_):
    with Path(log).open("a") as out:
        print(field.get_text(), file=out)
    status.set_text("Confirmed")


button.connect("clicked", submit)
win.show_all()
button.grab_focus()
Gtk.main()
