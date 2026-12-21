"""Progress and evidence checks using only observations, never the benchmark scorer."""

import re
from dataclasses import dataclass, field

COMMIT = re.compile(
    r"\b(submit|send|confirm|pay|purchase|order|delete|publish|save|post|book)\b|提交|发送|确认|支付|删除|发布|保存",
    re.I,
)


def state_of(el):
    return (
        el["role"],
        el.get("title") or "",
        el.get("value") or "",
        el.get("enabled", True),
    )


def signature(table):
    # Ignore IDs and positions. A repaint alone cannot prove progress.
    return tuple(sorted(map(state_of, table.elements.values())))


def page_hint(table, goal="", progress=None):
    """Infer a page of vertically stacked links above a numbered pagination row."""
    links = [
        (k, el)
        for k, el in table.elements.items()
        if el["role"] in ("AXLink", "AXButton") and el.get("enabled", True)
    ]
    current = [
        el
        for _, el in links
        if el.get("value") == "current page" and (el.get("title") or "").isdecimal()
    ]
    if len(current) != 1:
        return ""
    active = current[0]
    numbers = [
        (k, el)
        for k, el in links
        if abs(el["y"] - active["y"]) <= 4 and (el.get("title") or "").isdecimal()
    ]
    if len(numbers) < 2:
        return ""
    rows = sorted(
        (el["y"], k, el["x"])
        for k, el in links
        if el["role"] == "AXLink"
        and el["y"] + el["h"] < active["y"]
        and el.get("title")
    )
    if not rows or max(x for _, _, x in rows) - min(x for _, _, x in rows) > 8:
        return ""
    if any(b[0] - a[0] < 8 for a, b in zip(rows, rows[1:])):
        return ""
    if len(active["title"]) > 6:
        return ""
    page = int(active["title"])
    size = len(rows)
    if progress is not None:
        if page == 1:
            progress.page_size = size
        elif progress.page_size:
            size = progress.page_size
    ranks = re.findall(
        r"\b([1-9]\d{0,5})(?:st|nd|rd|th)\s+(?:search\s+)?(?:result|item|link)\b|第\s*([1-9]\d{0,5})\s*(?:个|条|项)",
        goal,
        re.I,
    )
    if len(ranks) == 1 and (page == 1 or (progress and progress.page_size)):
        rank = int("".join(ranks[0]))
        index, offset = divmod(rank - 1, size)
        if page == index + 1 and offset < len(rows):
            target = rows[offset][1]
            return (
                f"Page {page}, {size} items per page. Requested position {rank} is "
                f"the visible link #{target}. If consistent with the task, click #{target} now."
            )
        targets = [k for k, el in numbers if el["title"] == str(index + 1)]
        if page != index + 1 and len(targets) == 1:
            return (
                f"Requested position {rank} is on page {index + 1} assuming {size} items per page. "
                f"Navigate with click #{targets[0]} then look."
            )
    pages = ", ".join(f"page {el['title']} = #{k}" for k, el in numbers)
    positions = ", ".join(
        f"result {(page-1)*size+i} = #{k}" for i, (_, k, _) in enumerate(rows, 1)
    )
    return (
        f"Current page {page}. Pagination: {pages}. Estimated positions assuming "
        f"{size} results per page: {positions}. Use the result link, not a page "
        "number, when it is visible. After navigating, look before another action."
    )


@dataclass
class Progress:
    attempted: set = field(default_factory=set)
    submitted: bool = False
    page_size: int = 0
    stalled: int = 0
    last: tuple | None = None
    hint: str = ""

    def observe(self, table):
        state = signature(table)
        self.stalled = self.stalled + 1 if state == self.last else 0
        self.last = state
        return self.stalled < 3

    def prepare(self, action, table):
        if action[0] == "element":
            el = table.get(action[1])
            label = el.get("title") or ""
            commit = action[2] is None and bool(COMMIT.search(label))
            target = (el["role"], label, el["x"], el["y"], action[2])
        else:
            commit = action == ["key", "Enter"]
            target = tuple(action)
        if commit and self.submitted:
            raise ValueError("submission_already_attempted")
        key = (signature(table), target)
        if key in self.attempted:
            raise ValueError("repeated_action")
        return key, commit

    def sent(self, ticket):
        key, commit = ticket
        self.attempted.add(key)
        self.submitted |= commit


def confirmation(answer, table, initial):
    """Every cited control must be both real and new or changed."""
    if not re.fullmatch(r"VERIFIED(?: #[1-9][0-9]{0,3}){1,12}", answer.strip()):
        return False
    ids = answer.split()[1:]
    if len(set(ids)) != len(ids):
        return False
    for item in ids:
        el = table.get(int(item[1:]))
        if (
            not el
            or not (el.get("title") or el.get("value"))
            or state_of(el) in initial
        ):
            return False
    return True
