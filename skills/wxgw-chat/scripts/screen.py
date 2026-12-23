"""Single-writer adapter for a verified screenshot transport (no GUI actions here)."""

import re
import time

from capabilities import MAX_TEXT, ChangedFrame, allowed, image_for
from draft import prepare


def tick(store, run, snapshot, facts="", settle=0.55):
    """run('check') verifies room, then returns 'unchanged' or 'changed <frame id>'.
    run('reply', id, text=...) MUST verify target, frame and empty draft again.
    Only return 'sent' after verifying the receipt. Exceptions are ambiguous.
    """
    head = store.batch()
    if head and head[0]["state"] == "sending":
        return "receipt unknown"
    sig = run("check")
    if sig == "unchanged":
        return "watching"
    if not re.fullmatch(r"changed [0-9a-f]{64}", sig):
        return "paused"
    time.sleep(settle)
    if run("check") != sig:
        return "settling"
    event = sig.split()[1]
    if head and head[0]["event"] != event:
        if head[0]["state"] != "draft":
            return "queue conflict"
        store.transition(head[0]["event"], "discard")
    try:
        action, text = prepare(
            store, event, snapshot, facts, current=lambda: run("check") == sig
        )
    except ChangedFrame:
        return "settling"
    if run("check") != sig:
        if text:
            store.transition(event, "discard")
        return "settling"
    if not text:
        run("skip", event)
        return "skip " + action
    data = image_for(store, event)
    grants = allowed(store)
    if (data and "image" not in grants) or (
        len(text) > 63 and "long_text" not in grants
    ):
        store.transition(event, "discard")
        run("skip", event)
        return "permission revoked"
    if not text.startswith("AI：") or len(text) > MAX_TEXT + 3:
        return "invalid draft"
    store.transition(event, "claim")
    if data:
        import base64

        result = run("picture", event, text=base64.b64encode(data).decode("ascii"))
    else:
        result = run("reply", event, text=text + "\n")
    if result != "sent":
        return "receipt unknown"
    store.transition(event, "ack")
    store.index()
    return "sent"
