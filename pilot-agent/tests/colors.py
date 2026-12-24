"""Two real, accessible buttons. No screen or microphone input outside Xvfb."""

import sys
from pathlib import Path

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk

green, expected, receipt = sys.argv[1:]
win = Gtk.Window(title="Duplex colors")
win.set_default_size(620, 360)
box = Gtk.Box(spacing=35)
box.set_border_width(35)
win.add(box)
css = Gtk.CssProvider()
css.load_from_data(b"""
button {background-image:none; font-size:100px; font-weight:bold; color:white; text-shadow:none; border:0; box-shadow:none;}
#hidden {background-color:#58616c;}
#green {background-color:#159447;}
#red {background-color:#c82130;}
""")
Gtk.StyleContext.add_provider_for_screen(
    Gdk.Screen.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
)
status = Gtk.Label(label="Ready")


def clicked(button):
    name = button.get_label()
    with Path(receipt).open("a") as f:
        f.write(name + "\n")
    status.set_text("Confirmed" if name == expected else "Wrong")


layout = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
box.pack_start(layout, True, True, 0)
row = Gtk.Box(spacing=35, homogeneous=True)
layout.pack_start(row, True, True, 0)
layout.pack_end(status, False, False, 0)
buttons = {}
for name in "AB":
    b = Gtk.Button(label=name)
    b.set_name("green" if name == green else "red")
    b.connect("clicked", clicked)
    buttons[name] = b
    row.pack_start(b, True, True, 0)


def swap():
    hide = Path(receipt).with_name("hide")
    if hide.exists():
        for button in buttons.values():
            button.set_name("hidden")
        hide.unlink()
        return False
    flag = Path(receipt).with_name("swap")
    if flag.exists():
        for name, button in buttons.items():
            button.set_name("red" if name == green else "green")
        flag.unlink()
        return False
    return True


GLib.timeout_add(30, swap)
win.show_all()
Gtk.main()
