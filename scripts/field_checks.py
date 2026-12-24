"""Optional local checks for an explicitly configured, single-window form."""


def validate(checks):
    if not isinstance(checks, dict) or not 1 <= len(checks) <= 7:
        raise ValueError("invalid_field_checks")
    for name, rule in checks.items():
        literal = isinstance(rule, str) and 0 < len(rule) <= 256
        numeric = (
            isinstance(rule, dict)
            and set(rule) == {"digits_from_label"}
            and type(rule["digits_from_label"]) is int
            and 1 <= rule["digits_from_label"] <= 32
        )
        if not isinstance(name, str) or not name.strip() or not (literal or numeric):
            raise ValueError("invalid_field_checks")
    return checks


def resolve(checks, rows, nodes, read_text):
    """Return private expectations to the host only. Export just status bits."""
    expected = {}
    for name, rule in checks.items():
        fields = [r for r in rows if r["name"] == name and "set_text" in r["actions"]]
        if len(fields) != 1:
            raise ValueError("field_unavailable")
        field = fields[0]
        if isinstance(rule, dict):
            labels = [
                r["name"]
                for r in rows
                if r["role"] == "label"
                and r["enabled"]
                and len(r["name"]) == rule["digits_from_label"]
                and r["name"].isascii()
                and r["name"].isdigit()
            ]
            if len(labels) != 1:
                raise ValueError("field_source_ambiguous")
            rule = labels[0]
        node = nodes[field["id"]]
        # No truncated read can count as an exact match.
        length = node.get_character_count()
        if length < 0:
            raise ValueError("field_unavailable")
        field["empty"] = length == 0
        field["matches_expected"] = (
            length == len(rule) and read_text(node, 0, -1) == rule
        )
        expected[field["id"]] = rule
    return expected


def check_write(result, expected, nodes, read_text):
    if result["op"] == "set_text":
        key = result["id"]
        if key not in expected or expected[key] != result["value"]:
            raise ValueError("field_value_mismatch")
        if nodes[key].get_character_count() != 0:
            raise ValueError("field_occupied")
    elif result["op"] == "invoke":
        for key, text in expected.items():
            node = nodes[key]
            if (
                node.get_character_count() != len(text)
                or read_text(node, 0, -1) != text
            ):
                raise ValueError("field_value_mismatch")
