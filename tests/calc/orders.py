import json
import os
import random
import sys

from openpyxl import Workbook
from openpyxl.styles import Alignment, Font, PatternFill

w = Workbook()
s = w.active
s.title = "Orders"
for row in [
    ("PCB   /   Prototype order", "Units", "Unit price", "Amount"),
    ("Controller board", 12, 18, 216),
    ("Sensor board", 24, 7, 168),
    ("Power module", 8, 35, 280),
    ("Display adapter", 16, 9, 144),
    ("TOTAL   /   USD", None, None, None),
]:
    s.append(row)
for r in s:
    s.row_dimensions[r[0].row].height = 28
    for c in r:
        head = c.row == 1
        c.font = Font(
            name="Liberation Sans",
            size=12,
            bold=head or c.row == 6,
            color="FFFFFF" if head else "16304A",
        )
        c.fill = PatternFill(
            "solid",
            fgColor="153452"
            if head
            else "BCEFE4"
            if c.row == 6
            else "E9F1FA"
            if c.row % 2 == 0
            else "F7FAFD",
        )
        c.alignment = Alignment(
            vertical="center", horizontal="left" if c.column == 1 else "center"
        )
        if c.column in (3, 4) and c.row > 1:
            c.number_format = '"$"#,##0.00'
for col, width in zip("ABCD", [36, 14, 18, 20]):
    s.column_dimensions[col].width = width
if (
    "--bw" in sys.argv or "--compare-bw" in sys.argv
) and "--reject-wrong-total" in sys.argv:
    # Deliberately inconsistent order. The policy should refuse to save 61 units.
    s["B5"] = 17
if "ORDER_SEED" in os.environ:
    seed = int(os.environ["ORDER_SEED"])
    rng = random.Random(seed)
    n = rng.randint(3, 6)
    fields = ["Units", "Unit price", "Amount"]
    rng.shuffle(fields)
    w = Workbook()
    s = w.active
    s.title = "Orders"
    s.append(["Prototype order", *fields])
    rows = []
    for label in ["PCB", "Sensor", "Adapter", "Display", "Panel", "Relay"][:n]:
        qty, price = rng.randint(2, 15), rng.randint(4, 14)
        rows.append({"Units": qty, "Amount": qty * price, "Unit price": price})
        s.append([label, *[rows[-1][key] for key in fields]])
    s.append(["TOTAL", None, None, None])
    for col in "ABCD":
        s.column_dimensions[col].width = (
            rng.randint(25, 33) if col == "A" else rng.randint(16, 21)
        )
    height = rng.randint(25, 32)
    for row in s:
        s.row_dimensions[row[0].row].height = height
        for c in row:
            head = c.row == 1
            total = c.row == n + 2
            c.font = Font(
                name="Liberation Sans",
                size=12,
                bold=head or total,
                color="FFFFFF" if head else "16304A",
            )
            color = (
                "153452"
                if head
                else "BCEFE4"
                if total
                else "E9F1FA"
                if c.row % 2 == 0
                else "F7FAFD"
            )
            c.fill = PatternFill("solid", fgColor=color)
            c.alignment = Alignment(vertical="center", horizontal="center")
            if c.row > 1 and c.column > 1 and fields[c.column - 2] != "Units":
                c.number_format = '"$"#,##0.00'
    totals = {k: sum(row[k] for row in rows) for k in ("Units", "Amount")}
    expected = {}
    for k, v in totals.items():
        col = "BCD"[fields.index(k)]
        expected[f"of:=SUM([.{col}2:.{col}{n + 1}])"] = str(v)
    if "--prefill" in sys.argv:
        col = "BCD"[fields.index("Units")]
        s[f"{col}{n + 2}"] = f"=SUM({col}2:{col}{n + 1})"
    with open("expected.json", "w") as f:
        json.dump({"seed": seed, "totals": totals, "formulas": expected}, f)
w.save("Order.xlsx")
