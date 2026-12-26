import base64
import io
import json
import unittest

from PIL import Image

from stream_control import Session


def frame(seq, color):
    buf = io.BytesIO()
    Image.new("RGB", (150, 96), color).save(buf, "PNG")
    return dict(seq=seq, capture=dict(mode="parallel", age_ms=1), image=dict(kind="full"),
                png_base64=base64.b64encode(buf.getvalue()).decode())


class Fake:
    def __init__(self, action):
        self.sent = []
        packets = [{"turn": 1}, {"action": json.dumps(action)}, {"turn": 1, "end": True}]
        self.reader = io.BytesIO(b"".join(json.dumps(p).encode()+b"\n" for p in packets))

    def settimeout(self, timeout):
        pass

    def makefile(self, mode):
        return self.reader

    def sendall(self, data):
        self.sent.append(json.loads(data))


class TestStream(unittest.TestCase):
    def choose(self, action, color="red", guard=True):
        wire = Fake(action)
        self.wire = wire
        view = dict(view="v", writable=True,
                    controls=[dict(name="Apply", id="c4", enabled=True, actions=["invoke"])])
        frames = iter([frame(1, "red"), frame(2, color)])
        return Session(wire).select(view, lambda: next(frames), [2, 2, 60, 46],
                                    lambda r, im: guard, "Confirm when ready", ["Apply"])

    def test_sends_only_crop(self):
        result = self.choose(["invoke", "Apply"])
        self.assertEqual(result, dict(view="v", steps=[dict(id="c4", action="invoke")]))
        data = base64.b64decode(self.wire.sent[0]["png"])
        self.assertEqual(Image.open(io.BytesIO(data)).size, (60, 46))

    def test_changed_surface_or_bad_action(self):
        with self.assertRaisesRegex(ValueError, "visual_target_changed"):
            self.choose(["invoke", "Apply"], "blue")
        with self.assertRaisesRegex(ValueError, "unapproved_action"):
            self.choose(["invoke", "Delete"])
        with self.assertRaisesRegex(ValueError, "unexpected_surface"):
            self.choose(["invoke", "Apply"], guard=False)
        self.assertFalse(self.wire.sent)


if __name__ == "__main__":
    unittest.main()
