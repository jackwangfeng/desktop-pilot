"""Verify the complete nonempty cell map, including repeated ODS rows/columns."""

NS = "{urn:oasis:names:tc:opendocument:xmlns:table:1.0}"


def sheet_matches(root, product, order):
    sheets = root.findall(".//" + NS + "table")
    if len(sheets) != 1:
        return False
    expected = {(1, 1): "Product", (1, 2): "Order", (2, 1): product, (2, 2): order}
    r = 1
    for row in sheets[0].iter(NS + "table-row"):
        c = 1
        rows = int(row.get(NS + "number-rows-repeated", "1"))
        for cell in row:
            if cell.tag not in (NS + "table-cell", NS + "covered-table-cell"):
                continue
            cols = int(cell.get(NS + "number-columns-repeated", "1"))
            text = "".join(cell.itertext())
            if cell.get(NS + "formula") is not None:
                return False
            occupied = text or any(
                k.endswith(("}value", "-value")) for k in cell.attrib
            )
            if occupied and (
                rows != 1 or cols != 1 or expected.pop((r, c), None) != text
            ):
                return False
            c += cols
        r += rows
    return not expected
