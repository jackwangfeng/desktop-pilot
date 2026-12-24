"""Disposable, offline GTK controls. Writes only in the trial directory."""

import json
import re
import sys
import time
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
from gi.repository import Gtk

kind, path, variant = sys.argv[1:]
root = Path(path)
layout = variant == "layout"
source = kind == "source"
Gtk.Settings.get_default().set_property("gtk-cursor-blink", False)
win = Gtk.Window(title="Reference" if source else "Workstation")
win.set_default_size(360 if source else 580, 400 if source else 550)
win.move(14 if source else 410, 80)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
box.set_border_width(32 if layout else 16)
win.add(box)


def add(widget):
    box.pack_start(widget, False, False, 0)
    return widget


def label(text):
    return add(Gtk.Label(label=text))


def record(action):
    with (root / "events").open("a") as log:
        print(
            json.dumps(
                [
                    time.monotonic_ns(),
                    action,
                    {k: v.get_text() for k, v in fields.items()},
                ]
            ),
            file=log,
        )


def submit(button):
    action = button.get_label()
    if kind == "rename":
        name = fields["New name"].get_text()
        if not re.fullmatch("[a-z]{3,12}[.]txt", name) or (root / name).exists():
            status.set_text("Invalid filename")
            record("Rejected")
            return
        (root / "draft.txt").rename(root / name)
    record(action)
    status.set_text("Completed")


def menu(button):
    record("Tools")
    status.set_text("Tools open")
    button.set_sensitive(False)
    for title in ["Cancel", "Export"] if layout else ["Export", "Cancel"]:
        option = add(Gtk.Button(label=title))
        option.connect("clicked", submit)
        option.show()


fields = {}
head = label("Reference sheet" if source else "Offline workstation")
head.set_markup('<span size="xx-large"><b>' + head.get_text() + "</b></span>")
if source:
    label("Project")
    label((root / "project").read_text())
    label("Ticket")
    label((root / "ticket").read_text())
else:
    status = label("Ready")
    if kind == "rename":
        label("Selected file: draft.txt")
    names = {
        "single": ["Title"],
        "form": ["City", "Team"],
        "menu": [],
        "rename": ["New name"],
        "transfer": ["Project", "Ticket"],
        "order": ["Item", "Quantity", "Location"],
    }[kind]
    for name in reversed(names) if layout else names:
        label(name)
        field = add(Gtk.Entry())
        field.get_accessible().set_name(name)
        field.set_size_request(-1, 42)
        fields[name] = field
    action = {"menu": "Tools", "rename": "Rename", "single": "Preview"}.get(
        kind, "Apply"
    )
    button = add(Gtk.Button(label=action))
    button.set_size_request(-1, 48)
    button.connect("clicked", menu if kind == "menu" else submit)
win.show_all()
if not source:
    button.grab_focus()
Gtk.main()
