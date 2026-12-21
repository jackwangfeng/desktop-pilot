"""Synthetic remote console. The local controller never sees the challenge in source."""

import os
import secrets
import tkinter as tk
from pathlib import Path

root = tk.Tk()
root.title("Remote task")
root.geometry("1024x768+0+0")
root.configure(bg="#eef3fa")
token = str(100000 + secrets.randbelow(900000))
receipt = Path(os.environ["RUN"]) / "receipt"


def accept():
    good = field.get() == token
    if good:
        receipt.write_text(field.get())
    status.configure(text="Verified" if good else "Try again")


tk.Label(
    root, text="REMOTE CONSOLE", font=("Arial", 20, "bold"), fg="#b4ffdd", bg="#0d3343"
).place(x=0, y=0, width=1024, height=84)
tk.Label(root, text="Ticket number", font=("Arial", 23), bg="#eef3fa").place(
    x=312, y=165, width=400, height=50
)
tk.Label(root, text=token, font=("Arial", 40, "bold"), bg="#eef3fa").place(
    x=312, y=224, width=400, height=80
)
field = tk.Entry(root, font=("Arial", 25), justify="center", bg="white", insertontime=0)
field.place(x=332, y=340, width=360, height=64)
tk.Button(
    root, text="Verify", font=("Arial", 22), command=accept, bg="#006558", fg="white"
).place(x=402, y=452, width=220, height=65)
status = tk.Label(root, text="", font=("Arial", 22), bg="#eef3fa")
status.place(x=332, y=564, width=360, height=64)
root.mainloop()
