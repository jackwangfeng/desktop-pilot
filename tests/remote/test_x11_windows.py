"""Integration with a private X server, GTK, AT-SPI, Rust core and pilot-cli."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / "target/release/pilot-cli"


def panel():
    import gi

    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk

    Gtk.Settings.get_default().set_property("gtk-cursor-blink", False)
    windows = []
    for i, name in enumerate(["Orchard Alpha", "Orchard Beta"]):
        win = Gtk.Window(title=name)
        windows.append(win)
        win.set_default_size(400, 300)
        win.move(40 + 480 * i, 60)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        win.add(box)
        box.add(Gtk.Label(label=name + " label"))
        nested = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        box.add(nested)
        entry = Gtk.Entry()
        entry.get_accessible().set_name("Ticket")
        nested.add(entry)
        status = Gtk.Label(label="Empty")
        entry.connect(
            "changed",
            lambda field, result=status: result.set_text(
                "Edited" if field.get_text() == "typed" else "Unexpected"
            ),
        )
        nested.add(status)
        password = Gtk.Entry()
        password.set_visibility(False)
        password.get_accessible().set_name("Private password")
        nested.add(password)
        win.show_all()
    print(*(w.get_window().get_xid() for w in windows), flush=True)
    Gtk.main()


def focus():
    return int(subprocess.check_output(["xdotool", "getwindowfocus", "-f"]))


class WindowTest(unittest.TestCase):
    @unittest.skipUnless(
        sys.platform.startswith("linux") and shutil.which("xvfb-run") and CLI.is_file(),
        "requires Linux Xvfb and cargo build -p pilot-web -p pilot-core --release",
    )
    def test_real_desktop(self):
        subprocess.run(
            [
                "xvfb-run",
                "-a",
                "-s",
                "-screen 0 1024x768x24 -nolisten tcp",
                "dbus-run-session",
                "--",
                "/usr/bin/python3",
                __file__,
                "exercise",
            ],
            cwd=ROOT,
            check=True,
            timeout=35,
        )

    def exercise(self):
        # Extra guard against invoking subprocess mode on an actual desktop.
        display = os.environ["DISPLAY"].split(":")[-1]
        pid = int(Path(f"/tmp/.X{display}-lock").read_text())
        self.assertEqual(Path(f"/proc/{pid}/exe").resolve().name, "Xvfb")
        with (
            tempfile.TemporaryDirectory() as tmp,
            subprocess.Popen(
                [sys.executable, __file__, "panel"], stdout=subprocess.PIPE, text=True
            ) as ui,
        ):
            try:
                a, b = map(int, ui.stdout.readline().split())
                time.sleep(0.6)
                for index, options in enumerate(
                    [[], ["--desktop"], ["--desktop", "--allow-actions"]]
                ):
                    sock = Path(tmp) / f"{index}.sock"
                    with subprocess.Popen(
                        [
                            sys.executable,
                            "scripts/remote_controls.py",
                            str(a),
                            "Orchard Alpha",
                            "--live",
                            "--socket",
                            str(sock),
                            *options,
                        ]
                    ) as server:
                        try:
                            for _ in range(100):
                                if sock.is_socket() or server.poll() is not None:
                                    break
                                time.sleep(0.05)
                            self.assertTrue(sock.is_socket())
                            with subprocess.Popen(
                                [CLI, sock, "session"],
                                stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE,
                                text=True,
                            ) as client:
                                try:
                                    self.check(client, a, b, index)
                                finally:
                                    client.stdin.close()
                            self.assertEqual(client.returncode, 0)
                            self.assertEqual(server.wait(timeout=4), 0)
                        finally:
                            if server.poll() is None:
                                server.terminate()
            finally:
                ui.terminate()

    def check(self, client, a, b, index):
        def send(op, **args):
            print(json.dumps({"op": op, **args}), file=client.stdin, flush=True)
            return json.loads(client.stdout.readline())

        subprocess.run(["xdotool", "windowfocus", "--sync", str(a)], check=True)
        self.assertEqual(
            send("select_window", xid=b)["error"],
            "outside_scope" if index == 0 else "window_not_listed",
        )
        windows = send("list_windows")
        self.assertEqual(windows["scope"], "desktop" if index else "single")
        self.assertEqual(
            {w["xid"] for w in windows["windows"]}, {a, b} if index else {a}
        )
        self.assertEqual(windows["selected"], a)
        if index == 0:
            self.assertEqual(send("select_window", xid=b)["error"], "outside_scope")
            return
        old = send("observe")
        self.assertEqual(old["window"]["xid"], a)
        self.assertEqual(send("select_window", xid=b)["window"]["xid"], b)
        self.assertEqual(focus(), a)
        fresh = send("observe")
        self.assertEqual(fresh["window"]["xid"], b)
        self.assertEqual(fresh["stats"]["kind"], "full")
        self.assertEqual(fresh["stats"]["seq"], 1)
        rows = fresh["controls"]
        tree = {x["id"]: x for x in rows}
        self.assertEqual(len(rows), len(tree))
        self.assertIsNone(rows[0]["parent"])
        self.assertTrue(rows[0]["container"])
        for row in rows[1:]:
            self.assertTrue(tree[row["parent"]]["container"])
            self.assertEqual(tree[row["parent"]]["depth"] + 1, row["depth"])
            self.assertGreaterEqual(row["index"], 0)
        self.assertNotIn("Private password", str(rows))
        self.assertIn("Orchard Beta label", str(rows))
        entry = next(x for x in rows if x["name"] == "Ticket")
        self.assertGreaterEqual(entry["depth"], 3)
        result = send("focus_window")
        if index == 1:
            self.assertEqual(result["error"], "read_only")
            self.assertEqual(focus(), a)
            return
        self.assertTrue(result["ok"])
        self.assertEqual(focus(), b)
        self.assertEqual(
            send("set_text", id=entry["id"], frame=fresh["frame"], value="bad")[
                "error"
            ],
            "expired_frame",
        )
        time.sleep(
            0.35
        )  # Let the GTK focus transition finish before acquiring a write lease.
        latest = send("observe")
        self.assertEqual(latest["stats"]["kind"], "full")
        self.assertIn(entry["id"], {x["id"] for x in latest["controls"]})
        self.assertTrue(
            send("set_text", id=entry["id"], frame=latest["frame"], value="typed")["ok"]
        )
        time.sleep(0.15)
        self.assertIn("Edited", {row["name"] for row in send("observe")["controls"]})
        self.assertEqual(send("select_window", xid=a)["window"]["xid"], a)
        original = send("observe")
        self.assertEqual(original["window"]["xid"], a)
        self.assertIn("Empty", {row["name"] for row in original["controls"]})
        self.assertEqual(focus(), b)


if __name__ == "__main__":
    if sys.argv[1:] == ["panel"]:
        panel()
    elif sys.argv[1:] == ["exercise"]:
        WindowTest().exercise()
    else:
        unittest.main()
