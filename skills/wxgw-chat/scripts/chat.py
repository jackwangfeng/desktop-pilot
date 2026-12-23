"""Channel-independent chat state. JSON stdin/stdout or import Store."""

import hashlib
import http.client
import json
import math
import os
import re
import sqlite3
import sys
import time
import unicodedata
from array import array
from contextlib import contextmanager
from pathlib import Path

ROOT = (
    Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state")) / "wxgw-chat"
)
MODEL = "BAAI/bge-m3"
COLUMNS = "id,event,sender,body,answer,at,state"


def embed(texts):
    """Loopback only. Never forward a conversation through system proxies."""
    conn = http.client.HTTPConnection(
        "127.0.0.1", int(os.getenv("WXGW_EMBED_PORT", "8181")), timeout=2
    )
    try:
        conn.request("GET", "/health")
        info = json.load(conn.getresponse())
        if info.get("model") != MODEL or info.get("dim") != 1024:
            raise ValueError("wrong embedding service")
        conn.request(
            "POST",
            "/embed",
            json.dumps({"inputs": texts}),
            {"Content-Type": "application/json"},
        )
        vectors = json.load(conn.getresponse())
        if len(vectors) != len(texts):
            raise ValueError("wrong count")
        result = []
        for v in vectors:
            norm = math.sqrt(sum(x * x for x in v))
            if len(v) != 1024 or not math.isfinite(norm) or not norm:
                raise ValueError("invalid embedding")
            result.append(array("f", (x / norm for x in v)).tobytes())
        return result
    except (
        OSError,
        http.client.HTTPException,
        ValueError,
        TypeError,
        AttributeError,
        OverflowError,
    ):
        return None
    finally:
        conn.close()


def terms(text):
    text = unicodedata.normalize("NFKC", text).casefold()
    words = set(re.findall("[a-z0-9]+", text))
    for run in re.findall(r"[一-鿿]+", text):
        words.update(run[i : i + 2] for i in range(max(1, len(run) - 1)))
    return words


def ident(value):
    if not isinstance(value, str) or not value.strip() or len(value) > 256:
        raise ValueError("invalid identifier")
    return value


class Store:
    def __init__(self, account, room, path=None):
        self.scope = json.dumps([ident(account), ident(room)], ensure_ascii=False)
        path = Path(path or os.getenv("WXGW_CHAT_DB", ROOT / "chat.db")).expanduser()
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.touch(mode=0o600, exist_ok=True)
        path.chmod(0o600)
        self.db = sqlite3.connect(path, timeout=6)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
        PRAGMA journal_mode=WAL;
        PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS images(scope TEXT NOT NULL,event TEXT NOT NULL,created REAL NOT NULL,png BLOB,PRIMARY KEY(scope,event));
        CREATE TABLE IF NOT EXISTS forgotten(scope TEXT, digest TEXT, PRIMARY KEY(scope,digest));
        CREATE TABLE IF NOT EXISTS turns(
          id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, event TEXT NOT NULL,
          sender TEXT NOT NULL, body TEXT NOT NULL, answer TEXT NOT NULL DEFAULT '',
          at REAL NOT NULL, state TEXT NOT NULL, parent INTEGER, vec BLOB, model TEXT,
          UNIQUE(scope,event));
        CREATE INDEX IF NOT EXISTS history ON turns(scope,state,id);
        CREATE UNIQUE INDEX IF NOT EXISTS flight ON turns(scope) WHERE state='sending';
        """)

    @contextmanager
    def write(self):
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            yield

    def forgotten(self, event):
        digest = hashlib.sha256(ident(event).encode()).hexdigest()
        return (
            self.db.execute(
                "SELECT 1 FROM forgotten WHERE scope=? AND digest=?",
                (self.scope, digest),
            ).fetchone()
            is not None
        )

    def get(self, event):
        row = self.db.execute(
            f"SELECT {COLUMNS} FROM turns WHERE scope=? AND event=?",
            (self.scope, ident(event)),
        ).fetchone()
        if row:
            return dict(row)
        return {"state": "forgotten"} if self.forgotten(event) else None

    def receive(self, event, sender, body):
        if not isinstance(body, str) or not body.strip() or len(body) > 4000:
            raise ValueError("invalid message")
        with self.write():
            if self.forgotten(event):
                return {"state": "forgotten"}
            self.db.execute(
                """INSERT INTO turns(scope,event,sender,body,at,state)
              VALUES(?,?,?,?,?,'queued') ON CONFLICT(scope,event) DO NOTHING""",
                (self.scope, ident(event), ident(sender), body, time.time()),
            )
            row = self.get(event)
            if (row["sender"], row["body"]) != (sender, body):
                raise ValueError("event collision")
            return row

    def batch(self):
        rows = self.db.execute(
            f"""SELECT {COLUMNS} FROM turns WHERE scope=?
          AND state IN ('queued','draft','sending') ORDER BY id LIMIT 8""",
            (self.scope,),
        ).fetchall()
        out = []
        for row in rows:
            if out and (
                row["state"] != "queued"
                or row["sender"] != out[0]["sender"]
                or out[0]["state"] != "queued"
                or row["at"] - out[0]["at"] > 3
            ):
                break
            out.append(dict(row))
        return out

    def screen_draft(self, event, topic, answer):
        # The model extracts the topic and writes its draft in one pass.
        # No separate queued event can survive a crash here.
        with self.write():
            prior = self.get(event)
            if prior:
                return prior
            if self.batch():
                raise ValueError("resolve previous screen first")
            self.db.execute(
                """INSERT INTO turns(scope,event,sender,body,answer,at,state)
                          VALUES(?,?,'screen',?,?,?,'draft')""",
                (self.scope, ident(event), topic, answer, time.time()),
            )
            return self.get(event)

    def draft(self, events, answer):
        if not isinstance(answer, str) or not answer.strip() or len(answer) > 4000:
            raise ValueError("invalid draft")
        with self.write():
            rows = self.batch()
            if (
                not events
                or events != [r["event"] for r in rows]
                or rows[0]["state"] != "queued"
            ):
                raise ValueError("stale batch")
            for r in rows[:-1]:
                self.db.execute(
                    "UPDATE turns SET state='attached',parent=? WHERE id=?",
                    (rows[-1]["id"], r["id"]),
                )
            self.db.execute(
                "UPDATE turns SET state='draft',answer=? WHERE id=?",
                (answer, rows[-1]["id"]),
            )

    def transition(self, event, action):
        old, new = {
            "claim": ("draft", "sending"),
            "ack": ("sending", "sent"),
            "not_sent": ("sending", "draft"),
            "skip": ("queued", "skipped"),
            "discard": ("draft", "skipped"),
        }[action]
        with self.write():
            cur = self.db.execute(
                """UPDATE turns SET state=? WHERE scope=? AND event=? AND state=?""",
                (new, self.scope, event, old),
            )
            if cur.rowcount != 1:
                raise ValueError("invalid delivery state")
            if action in ("ack", "discard"):
                self.db.execute(
                    "UPDATE turns SET state=? WHERE scope=? AND parent=? AND state='attached'",
                    (
                        "merged" if action == "ack" else "skipped",
                        self.scope,
                        self.get(event)["id"],
                    ),
                )
        return self.get(event)

    def reset(self):
        with self.write():
            if self.db.execute(
                "SELECT 1 FROM turns WHERE scope=? AND state='sending'", (self.scope,)
            ).fetchone():
                raise ValueError("resolve uncertain delivery first")
            self.db.execute("DELETE FROM images WHERE scope=?", (self.scope,))
            self.db.executemany(
                "INSERT OR IGNORE INTO forgotten VALUES(?,?)",
                (
                    (self.scope, hashlib.sha256(row[0].encode()).hexdigest())
                    for row in self.db.execute(
                        "SELECT event FROM turns WHERE scope=?", (self.scope,)
                    )
                ),
            )
            return self.db.execute(
                "DELETE FROM turns WHERE scope=?", (self.scope,)
            ).rowcount

    def index(self):
        rows = self.db.execute(
            """SELECT id,body,answer FROM turns WHERE scope=?
            AND state IN ('sent','merged') AND (model IS NOT ? OR vec IS NULL)
            ORDER BY id DESC LIMIT 16""",
            (self.scope, MODEL),
        ).fetchall()
        if not rows:
            return 0
        vectors = embed([r["body"][:600] + " " + r["answer"][:400] for r in rows])
        if not vectors:
            return 0
        with self.write():
            self.db.executemany(
                "UPDATE turns SET vec=?,model=? WHERE scope=? AND id=?",
                [(v, MODEL, self.scope, r["id"]) for v, r in zip(vectors, rows)],
            )
        return len(rows)

    def context(self, query, recent=10, limit=4):
        if not isinstance(query, str) or not 0 <= recent <= 30 or not 1 <= limit <= 20:
            raise ValueError("invalid query")
        self.index()
        rows = self.db.execute(
            f"""SELECT {COLUMNS},model,vec FROM turns WHERE scope=?
           AND state IN ('sent','merged') ORDER BY id DESC LIMIT 3000""",
            (self.scope,),
        )
        latest = []
        ranked = []
        tokens = terms(query)
        q = None
        attempted = False
        for row in rows:
            item = {k: row[k] for k in ("id", "sender", "body", "answer", "at")}
            if len(latest) < recent:
                latest.append(item)
                continue
            if not query.strip():
                break
            words = terms(row["body"] + " " + row["answer"])
            lex = len(tokens & words) / math.sqrt(max(1, len(tokens) * len(words)))
            sim = 0
            if row["model"] == MODEL and row["vec"] and len(row["vec"]) == 4096:
                if not attempted:
                    vectors = embed([query[:600]])
                    attempted = True
                    if vectors:
                        q = array("f", vectors[0])
                if q is not None:
                    sim = sum(a * b for a, b in zip(q, array("f", row["vec"])))
            if sim >= 0.48 or lex >= 0.12:
                ranked.append(
                    dict(
                        item,
                        score=round(max(lex, 0.86 * sim + 0.14 * lex), 4),
                        cosine=round(sim, 4),
                    )
                )
        ranked.sort(key=lambda r: r["score"], reverse=True)
        return {
            "recent": latest[::-1],
            "related": ranked[:limit],
            "mode": "hybrid"
            if q is not None
            else "lexical"
            if attempted or ranked
            else "recent",
        }

    def prompt(self):
        rows = self.batch()
        if not rows or rows[0]["state"] != "queued":
            raise ValueError("no queued batch at head")
        return {
            "messages": rows,
            "history": self.context("\n".join(r["body"] for r in rows)),
        }


def main():
    os.umask(0o077)
    data = json.load(sys.stdin)
    store = Store(data.pop("account"), data.pop("room"))
    methods = (
        "receive",
        "get",
        "batch",
        "draft",
        "transition",
        "index",
        "context",
        "prompt",
        "reset",
    )
    method = data.pop("op")
    if method not in methods:
        raise ValueError("unknown operation")
    print(json.dumps(getattr(store, method)(**data), ensure_ascii=False))


if __name__ == "__main__":
    main()
