"""DesktopPilot Live. Tk widgets are updated only on the Tk thread."""

import tkinter as tk
from tkinter import font

from PIL import Image, ImageTk

BG = "#0c121b"
PANEL = "#151e2b"
INSET = "#0e1622"
RULE = "#2a384b"
INK = "#edf4ff"
MUTED = "#9eafc6"
MINT = "#68e3bf"
BLUE = "#a6bbff"


class Viewer:
    def __init__(self, root, on_owner, on_action):
        self.root, self.on_owner, self.on_action = root, on_owner, on_action
        root.title("DesktopPilot Live")
        root.geometry("1024x768+0+0")
        root.resizable(False, False)
        self.c = tk.Canvas(root, width=1024, height=768, highlightthickness=0, bg=BG)
        self.c.pack()
        self.owner = "human"
        self.regions = []
        self.selected = None
        self.photo = None
        self.image = None
        self.zoom = 0
        self.origin = (0, 0)
        self.preview = False
        self.restored = False
        self.drag = None
        self.zoom_keys = []
        self.keys = {}
        self.fonts = {}
        self.controls = {}
        self._layout()
        self._mode()
        self.c.bind("<Button-1>", self._press)
        self.c.bind("<B1-Motion>", self._pan)
        self.c.bind("<ButtonRelease-1>", self._release)
        for index in range(3):
            root.bind(f"<F{index + 1}>", lambda _, i=index: self.set_zoom(i))
        self.c.bind("<Motion>", self._hover)
        self.c.bind("<Leave>", lambda _: self.c.delete("hover"))
        root.bind("<Escape>", lambda _: self.set_owner("human"))
        root.bind("<F8>", lambda _: self.set_owner("ai"))
        root.after_idle(self.c.focus_force)

    def _box(self, x, y, w, h, color=PANEL, radius=14, **kw):
        r = radius
        return self.c.create_polygon(
            x + r,
            y,
            x + w - r,
            y,
            x + w,
            y,
            x + w,
            y + r,
            x + w,
            y + h - r,
            x + w,
            y + h,
            x + w - r,
            y + h,
            x + r,
            y + h,
            x,
            y + h,
            x,
            y + h - r,
            x,
            y + r,
            x,
            y,
            fill=color,
            smooth=True,
            **kw,
        )

    def _text(self, x, y, text, size=14, color=INK, bold=False, mono=False, **kw):
        spec = (
            "DejaVu Sans Mono" if mono else "DejaVu Sans",
            -size,
            "bold" if bold else "normal",
        )
        if spec not in self.fonts:
            self.fonts[spec] = font.Font(self.root, font=spec)
        return self.c.create_text(
            x,
            y,
            text=text,
            font=self.fonts[spec],
            fill=color,
            anchor=kw.pop("anchor", "w"),
            **kw,
        )

    def _layout(self):
        c = self.c
        self._box(24, 24, 38, 38, MINT, 10)
        c.create_polygon(33, 33, 54, 39, 44, 43, 40, 54, fill=BG)
        self._text(76, 43, "DesktopPilot", 22, bold=True)
        self._text(248, 44, "LIVE", 13, MINT, True, True)
        self._text(628, 43, "Drag to pan", 13, MUTED, anchor="e")
        for index, label in enumerate(("F1   Fit", "F2   1:1", "F3   2×")):
            x = 646 + index * 119
            self.zoom_keys.append(
                (
                    self._box(x, 24, 112, 38, MINT if index == 0 else PANEL, 9),
                    self._text(
                        x + 56,
                        43,
                        label,
                        14,
                        BG if index == 0 else INK,
                        True,
                        True,
                        anchor="center",
                    ),
                )
            )
        self._box(24, 86, 652, 530)
        self.quality = self._text(657, 138, "", 12, MINT, True, True, anchor="e")
        self.title = self._text(42, 115, "Waiting for window", 17, bold=True)
        self.position = self._text(42, 138, "", 12, MUTED, mono=True)
        self.ident = self._text(657, 114, "", 13, MINT, mono=True, anchor="e")
        c.create_rectangle(40, 160, 660, 600, fill=INSET, outline="")
        self.screen = c.create_image(350, 380, anchor="center")
        self._box(24, 632, 652, 112)
        self.hint = self._text(42, 657, "", 13, MUTED)
        self._box(40, 676, 490, 50, INSET, 9)
        self.entry = tk.Entry(
            c,
            relief="flat",
            borderwidth=0,
            bg=INSET,
            fg=INK,
            insertbackground=MINT,
            disabledbackground=INSET,
            selectbackground="#325b80",
            font=("DejaVu Sans Mono", -18),
        )
        self.entry.place(x=55, y=685, width=460, height=32)
        self.entry.bind("<Return>", self._send)
        self.send_box = self._box(542, 676, 118, 50, RULE, 9)
        self.send_text = self._text(
            601, 701, "Apply  ↵", 15, MUTED, True, anchor="center"
        )
        self._box(694, 86, 306, 176)
        self._text(714, 113, "Control", 17, bold=True)
        self._box(712, 138, 270, 50, INSET, 10)
        for name, x, label in (("human", 716, "Human"), ("ai", 849, "AI agent")):
            self.keys[name] = (
                self._box(x, 142, 129, 42, INSET, 8),
                self._text(x + 64, 163, label, 15, bold=True, anchor="center"),
            )
        self._text(714, 221, "Esc", 13, MINT, True, True)
        self._text(745, 221, "Take over", 13, MUTED)
        self._text(851, 221, "F8", 13, BLUE, True, True)
        self._text(875, 221, "Hand off", 13, MUTED)
        self._box(694, 278, 306, 276)
        self._text(714, 307, "Window stream", 17, bold=True)
        self.kind = self._text(978, 307, "IDLE", 12, MUTED, True, True, anchor="e")
        for i, label in enumerate(("Frame", "Response size", "Round trip", "Controls")):
            y = 357 + i * 51
            c.create_line(714, y - 26, 979, y - 26, fill=RULE)
            self._text(714, y, label, 14, MUTED)
            self.controls[label] = self._text(
                979, y, "—", 15, INK, True, True, anchor="e"
            )
        self._box(694, 570, 306, 174)
        self.dot = c.create_oval(714, 595, 724, 605, fill=MINT, outline="")
        self.mode = self._text(735, 600, "", 14, bold=True)
        self.message = self._text(
            714, 628, "Waiting for the first frame.", 15, INK, width=264, anchor="nw"
        )

    def status(self, text):
        text = " ".join(str(text).split())
        # Limit to the space available even for long backend errors.
        f = font.Font(self.root, font=self.c.itemcget(self.message, "font"))
        lines = [""]
        for word in text.split():
            line = (lines[-1] + " " + word).strip()
            if f.measure(line) > 260 and lines[-1]:
                lines.append(word)
            else:
                lines[-1] = line
        lines = lines[:5]
        for i, line in enumerate(lines):
            if f.measure(line) > 260:
                while line and f.measure(line + "…") > 260:
                    line = line[:-1]
                lines[i] = line + "…"
        self.c.itemconfigure(self.message, text="\n".join(lines))

    def _mode(self):
        accent = MINT if self.owner == "human" else BLUE
        for name, (bg, label) in self.keys.items():
            self.c.itemconfigure(bg, fill=accent if self.owner == name else INSET)
            self.c.itemconfigure(label, fill=BG if self.owner == name else MUTED)
        self.c.itemconfigure(
            self.mode,
            text="Human in control" if self.owner == "human" else "AI in control",
            fill=accent,
        )
        self.c.itemconfigure(self.dot, fill=accent)
        self._edit(None)
        self.c.delete("hover")

    def set_owner(self, owner):
        if owner not in self.keys:
            raise ValueError(owner)
        if self.preview and owner == "ai":
            self.status("AI handoff requires a lossless frame.")
            return
        if self.owner != owner:
            self.drag = None
            self.owner = owner
            self._mode()
            self.on_owner(owner)

    def _edit(self, item):
        self.selected = item["id"] if item else None
        self.entry.config(state="normal")
        self.entry.delete(0, "end")
        if item:
            self.entry.focus_set()
            hint = "Editing    /    " + (item["name"] or "Text field")[:40]
        else:
            self.entry.config(state="disabled")
            self.c.focus_set()
            hint = (
                "Select a remote field to edit, or click a button to activate it."
                if self.owner == "human"
                else "Manual input paused. Press Esc to take over."
            )
        if self.preview:
            hint = "Video preview. Controls resume when lossless detail returns."
        self.c.itemconfigure(self.hint, text=hint)
        self.c.itemconfigure(self.send_box, fill=MINT if item else RULE)
        self.c.itemconfigure(self.send_text, fill=BG if item else MUTED)
        self._highlight()

    def _highlight(self):
        self.c.delete("selection")
        for rect, item in self.regions:
            if self.selected == item["id"]:
                self.c.create_rectangle(
                    *rect, outline="#008975", width=3, tags="selection"
                )

    def _send(self, event=None):
        if self.preview or self.owner != "human" or self.selected is None:
            return
        value = self.entry.get()
        if not value.isprintable() or len(value) > 256:
            self.status("Enter 1 to 256 printable characters.")
            return
        key = self.selected
        self._edit(None)
        self.on_action(key, "set_text", value)

    def _hit(self, x, y):
        if not self.preview and self.owner == "human":
            for rect, item in self.regions:
                a, b, r, d = rect
                if a <= x < r and b <= y < d:
                    return rect, item
        return None, None

    def _hover(self, e):
        rect, item = self._hit(e.x, e.y)
        self.c.delete("hover")
        if rect:
            self.c.create_rectangle(*rect, outline="#3386c0", width=2, tags="hover")
        active = (
            item
            or (646 <= e.x <= 996 and 24 <= e.y <= 62)
            or (716 <= e.x <= 978 and 142 <= e.y <= 184)
            or (self.selected and 542 <= e.x <= 660 and 676 <= e.y <= 726)
        )
        self.c.config(cursor="hand2" if active else "")

    def _press(self, e):
        self.drag = None
        if 646 <= e.x <= 996 and 24 <= e.y <= 62:
            self.set_zoom((e.x - 646) // 119)
        elif 716 <= e.x <= 978 and 142 <= e.y <= 184:
            self.set_owner("human" if e.x < 847 else "ai")
        elif 542 <= e.x <= 660 and 676 <= e.y <= 726:
            self._send()
        elif self.image is not None and 40 <= e.x < 660 and 160 <= e.y < 600:
            _, item = self._hit(e.x, e.y)
            self.drag = (e.x, e.y, self.origin, item)

    def _pan(self, e):
        if self.drag is None:
            return
        x, y, (ox, oy), _ = self.drag
        dx, dy = x - e.x, y - e.y
        if max(abs(dx), abs(dy)) >= 3:
            # Even when clamped at an edge, dragging cancels activation.
            self.drag = (x, y, (ox, oy), None)
            self.c.config(cursor="fleur")
            if self.zoom:
                self.origin = (ox + round(dx / self.zoom), oy + round(dy / self.zoom))
                self._render()

    def _release(self, e):
        if self.drag is None:
            return
        self._pan(e)
        original = self.drag[-1]
        self.drag = None
        self._hover(e)
        _, item = self._hit(e.x, e.y)
        if not item or item != original:
            return
        if "set_text" in item["actions"]:
            self._edit(item)
        elif "invoke" in item["actions"]:
            self._edit(None)
            self.on_action(item["id"], "invoke", None)

    def set_zoom(self, zoom):
        if zoom not in (0, 1, 2):
            raise ValueError(zoom)
        self.drag = None
        self.zoom = zoom
        for index, (box, label) in enumerate(self.zoom_keys):
            self.c.itemconfigure(box, fill=MINT if index == zoom else PANEL)
            self.c.itemconfigure(label, fill=BG if index == zoom else INK)
        if self.image is not None:
            self._center()
            self._render()

    def _center(self):
        self.origin = (
            (
                (self.image.width - 620 // self.zoom) // 2,
                (self.image.height - 440 // self.zoom) // 2,
            )
            if self.zoom
            else (0, 0)
        )

    def _render(self, redraw=True):
        image = self.image
        if self.zoom:
            # Crop in original pixel coordinates before magnification.
            cw, ch = (
                min(image.width, 620 // self.zoom),
                min(image.height, 440 // self.zoom),
            )
            ox = max(0, min(self.origin[0], image.width - cw))
            oy = max(0, min(self.origin[1], image.height - ch))
            self.origin = (ox, oy)
            iw, ih = cw * self.zoom, ch * self.zoom
            if redraw:
                image = image.crop((ox, oy, ox + cw, oy + ch))
                if self.zoom == 2:
                    image = image.resize((iw, ih), Image.Resampling.NEAREST)
        else:
            scale = min(620 / image.width, 440 / image.height, 1)
            cw, ch = image.size
            ox = oy = 0
            iw, ih = max(1, round(cw * scale)), max(1, round(ch * scale))
            if redraw and (iw, ih) != image.size:
                image = image.resize((iw, ih), Image.Resampling.LANCZOS)
        if redraw:
            self.photo = ImageTk.PhotoImage(image, master=self.root)
            self.c.itemconfigure(self.screen, image=self.photo)
        x, y, width, height = self.state["window"]["rect"]
        left, top = 350 - iw // 2, 380 - ih // 2
        sx, sy = self.image.width / width, self.image.height / height
        self.regions = []
        for item in self.state["controls"]:
            if self.preview or not item["enabled"] or not item["actions"]:
                continue
            a, b, c, d = item["rect"]
            rect = (
                left + max(0, (a - x) * sx - ox) * iw / cw,
                top + max(0, (b - y) * sy - oy) * ih / ch,
                left + min(cw, (a + c - x) * sx - ox) * iw / cw,
                top + min(ch, (b + d - y) * sy - oy) * ih / ch,
            )
            if rect[0] < rect[2] and rect[1] < rect[3]:
                self.regions.append((rect, item))
        if self.selected and not any(
            item["id"] == self.selected and "set_text" in item["actions"]
            for _, item in self.regions
        ):
            self._edit(None)
        self._highlight()
        self.c.delete("hover")

    def update_frame(self, image, state, stats):
        w = state["window"]
        x, y, width, height = w["rect"]
        if self.photo is None:
            self.status("Connected to the remote window.")
        resized = self.image is None or image.size != self.image.size
        self.image, self.state = image, state
        if resized:
            self.drag = None
            self._center()
        kind = stats["kind"].lower()
        previous = self.preview
        self.preview = kind in ("h264", "hevc") or not stats.get("lossless", True)
        if previous != self.preview:
            self.drag = None
            self.restored = previous
            self._edit(None)
        self.c.itemconfigure(
            self.quality,
            text="PREVIEW   /   READ ONLY"
            if self.preview
            else ("LOSSLESS RESTORED" if self.restored else "LOSSLESS"),
            fill="#ffd586" if self.preview else MINT,
        )
        self._render(resized or kind != "same" or previous != self.preview)
        self.c.itemconfigure(self.title, text=w["title"][:38])
        self.c.itemconfigure(
            self.position, text=f"{width} × {height}    /    x {x}   y {y}"
        )
        self.c.itemconfigure(self.ident, text=f"ID  {w['xid']}")
        self.c.itemconfigure(self.kind, text=stats["kind"].upper(), fill=MINT)
        metrics = (
            f"#{stats['seq']}",
            f"{stats['bytes']:,} B",
            f"{stats['ms']:.1f} ms",
            str(len(state["controls"])),
        )
        for field, text in zip(self.controls.values(), metrics, strict=True):
            self.c.itemconfigure(field, text=text)
