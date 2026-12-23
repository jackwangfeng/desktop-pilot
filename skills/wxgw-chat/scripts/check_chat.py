"""Use disposable data only. Add --live for the local embedding integration."""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from chat import Store
from draft import model_context, prepare

LIVE = "--live" in sys.argv
if LIVE:
    sys.argv.remove("--live")


class TestChat(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.file = Path(folder.name) / "history.sqlite"
        self.store = self.open()
        if not LIVE:
            mock = patch("chat.embed", return_value=None)
            mock.start()
            self.addCleanup(mock.stop)

    def open(self, account="a", room="r"):
        store = Store(account, room, self.file)
        self.addCleanup(store.db.close)
        return store

    def send(self, s, key, body, answer="收到"):
        s.receive(key, "user", body)
        s.draft([key], answer)
        s.transition(key, "claim")
        s.transition(key, "ack")

    def test_reset_replay(self):
        self.send(self.store, "1", "old message")
        self.store.reset()
        self.assertEqual(
            self.store.receive("1", "u", "old message")["state"], "forgotten"
        )
        self.assertEqual(self.store.batch(), [])
        self.assertEqual(self.store.context("")["recent"], [])
        self.send(self.store, "2", "old message")

    def test_concurrent_claim(self):
        from concurrent.futures import ThreadPoolExecutor

        s = self.store
        s.receive("evt", "u", "hello")
        s.draft(["evt"], "hi")

        def attempt(_):
            db = Store("a", "r", self.file)
            try:
                db.transition("evt", "claim")
                return True
            except ValueError:
                return False
            finally:
                db.db.close()

        with ThreadPoolExecutor(8) as pool:
            self.assertEqual(sum(pool.map(attempt, range(8))), 1)

    def test_minimal_model_payload(self):
        s = self.store
        self.send(s, "secret-transport-key", "天气")
        s.receive("id2", "second-person", "继续")
        view = model_context(s.prompt())
        self.assertNotIn("secret-transport-key", str(view))
        self.assertNotIn("second-person", str(view))
        self.assertNotEqual(
            view["messages"][0]["speaker"], view["recent"][0]["speaker"]
        )

    def test_order(self):
        s = self.store
        for i, text in enumerate(["周一", "周一", "改周二", "哪天"]):
            s.receive(str(i), "a" if i < 3 else "b", text)
        self.assertEqual([r["body"] for r in s.batch()], ["周一", "周一", "改周二"])
        s.draft(["0", "1", "2"], "周二")
        self.assertFalse(s.context("")["recent"])
        s.transition("2", "claim")
        s.transition("2", "ack")
        self.assertEqual(s.prompt()["messages"][0]["sender"], "b")
        self.assertEqual(len(s.context("")["recent"]), 3)

    def test_isolation_and_delete(self):
        s = self.store
        self.send(s, "one", "早餐吃粥")
        for other in [self.open(room="x"), self.open(account="x")]:
            self.assertFalse(other.context("早餐", 0)["related"])
            self.send(other, "one", "别的会话")
            other.reset()
        self.assertEqual(self.open().context("")["recent"][0]["body"], "早餐吃粥")
        self.assertEqual(os.stat(self.file).st_mode & 0o777, 0o600)

    def test_ambiguous_delivery(self):
        s = self.store
        s.receive("id", "u", "问题")
        s.draft(["id"], "草稿")
        s.transition("id", "claim")
        s = self.open()
        self.assertEqual(s.receive("id", "u", "问题")["state"], "sending")
        for f in (
            s.reset,
            lambda: s.transition("id", "claim"),
            lambda: s.receive("id", "u", "替换"),
        ):
            with self.assertRaises(ValueError):
                f()
        self.assertFalse(s.context("")["recent"])
        s.transition("id", "not_sent")
        s.transition("id", "claim")
        s.transition("id", "ack")
        self.assertEqual(self.open().batch(), [])
        self.assertEqual(self.open().get("id")["state"], "sent")

    def test_adapter(self):
        s = self.store
        with (
            patch("draft.ocr", return_value="天气"),
            patch(
                "draft.generate", return_value=("REPLY", "今天的天气", "晴天")
            ) as gen,
        ):
            self.assertEqual(prepare(s, "img", "sample.png")[1], "AI：晴天")
            prepare(s, "img", "sample.png")
            self.assertEqual(gen.call_count, 1)
            s.transition("img", "claim")
            self.assertEqual(prepare(s, "img", "sample.png")[1], "")
            s.transition("img", "ack")
            self.assertEqual(prepare(s, "img", "sample.png")[1], "")
        with patch("draft.generate", return_value=("NOTICE", "", "")):
            s.receive("ad", "u", "系统通知")
            prepare(s)
            self.assertEqual(s.get("ad")["state"], "skipped")

    def test_fallback_reindex(self):
        s = self.store
        self.send(s, "1", "西瓜冰镇")
        with patch("chat.embed", return_value=None):
            self.assertEqual(s.context("西瓜", 0)["mode"], "lexical")
        if LIVE:
            self.assertEqual(s.index(), 1)

    @unittest.skipUnless(LIVE, "requires local BGE-M3")
    def test_paraphrase(self):
        s = self.store
        self.send(s, "a", "小狗去宠物医院打疫苗", "预约周五")
        self.send(s, "b", "晚上吃红烧肉", "记得买菜")
        self.send(s, "c", "开会用哪个投影仪", "用小会议室的")
        hits = self.open().context("犬类免疫接种安排在哪天", recent=1)
        print(hits["mode"], [(r["id"], r["cosine"]) for r in hits["related"]])
        self.assertEqual(hits["mode"], "hybrid")
        self.assertEqual(hits["related"][0]["body"], "小狗去宠物医院打疫苗")


if __name__ == "__main__":
    unittest.main()
