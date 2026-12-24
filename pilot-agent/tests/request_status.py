"""Read checkpoint states through both interfaces. POSIX only, no desktop."""
import fcntl
import json
from pathlib import Path
import subprocess as sp
import sys
import tempfile

from recovery_fields import Window, ID


def test(folder, binaries):
    w = Window(binaries / "pilot-agent", folder)
    try:
        def check(expected):
            raw = sp.check_output([folder / "pilot-agent", "--skills", folder / "skills",
                                   "--request-status", ID], text=True)
            resident = sp.run([binaries / "pilot-resident", "8888", "unused", "--skills",
                               folder / "skills"], text=True, capture_output=True, check=True,
                              input=json.dumps(dict(op="request_status", request_id=ID)) + "\n")
            a, b = json.loads(raw), json.loads(resident.stdout)
            assert a == b and a["ok"] and a["status"] == expected, (a, b)
            assert set(a) <= {"ok", "status", "field_intents", "button_intents"}

        check("not_found")
        w.learn()
        w.interrupt("drop:1", True)
        assert not w.problems, w.problems
        check("fields_pending_verification")
        path, = [p for p in (folder / "skills" / ".requests").iterdir() if p.stat().st_size]
        data = path.read_bytes()
        assert data.endswith(b":F")
        with path.open("rb") as locked:
            fcntl.flock(locked, fcntl.LOCK_EX)
            check("busy")
        for suffix, expected in [(b"", "prepared"), (b"FB", "button_unconfirmed"),
                                 (b"FBC", "receipt_verified"), (b"FC", "unconfirmed"),
                                 (b"FBF", "unconfirmed"), (b"F"*8, "unconfirmed")]:
            raw = data[:-1] + suffix
            path.write_bytes(raw)
            check(expected)
            assert path.read_bytes() == raw
        path.write_bytes(b"")
        check("unconfirmed")
        assert len(w.model.bodies) == 1
    finally:
        w.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        test(Path(folder), Path(sys.argv[1]).resolve())
    print("PASS request status, both interfaces")
