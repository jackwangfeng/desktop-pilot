"""Event-driven, single-submit transaction for a live DesktopPilot frame source."""

from time import monotonic


class GuardedActions:
    """read(events) returns an acknowledged frame or raises. Never retry writes.

    guard must verify the target on each frame. readback must prove the exact
    expected value using an independent control, clipboard or app receipt.
    """

    def __init__(self, read, guard, timeout=3):
        self.read = read
        self.guard = guard
        self.timeout = timeout
        self.committed = False
        self.filled = False
        self.failed = False
        self.reads = 0
        self.writes = 0
        self.at = 0.0

    def exchange(self, events=None):
        if self.failed:
            raise RuntimeError("session aborted")
        # On any transport or target failure stop, including an ambiguous write.
        self.failed = True
        self.reads += 1
        if events:
            self.writes += 1
        frame = self.read(events)
        if not self.guard(frame):
            raise RuntimeError("target changed")
        self.at = monotonic()
        self.failed = False
        return frame

    def _await(self, events, predicate):
        deadline = monotonic() + self.timeout
        frame = self.exchange(events)
        while monotonic() < deadline:
            if predicate(frame):
                return frame
            frame = self.exchange()
        self.failed = True
        raise TimeoutError("no receipt")

    def _authorize(self, predicate):
        # Model and external verifier can run for a long time. Refresh the
        # lease before any action that depends on their result.
        if not predicate(self.exchange()):
            raise RuntimeError("state changed")

    def fill(self, events, empty, ready):
        if self.filled or self.committed:
            raise RuntimeError("duplicate fill")
        self._authorize(empty)
        self.filled = True
        return self._await(events, ready)

    def submit(self, verify_events, submit_events, ready, readback, receipt):
        if self.committed:
            raise RuntimeError("duplicate submit")
        self._authorize(ready)
        self.committed = True
        verified = self._await(verify_events, readback)
        if monotonic() - self.at > 0.05:
            verified = self.exchange()
            if not readback(verified):
                raise RuntimeError("readback changed")
        if not ready(verified) or receipt(verified):
            raise RuntimeError("state changed")
        return self._await(submit_events, receipt)
