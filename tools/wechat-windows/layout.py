import json
from pathlib import Path

rooms = json.loads(Path("windows.json").read_text())
positions = list(rooms)


def layout(group, window=None):
    if window is None:
        from stack import snapshot

        window = snapshot()[0][group]
    x, y = window["x"], window["y"]
    end = y + rooms[group][4]
    return (
        x,
        y,
        (x + 11, y + 38, x + 254, y + 71),
        (x + 7, y + 80, x + rooms[group][2] - 7, end),
    )
