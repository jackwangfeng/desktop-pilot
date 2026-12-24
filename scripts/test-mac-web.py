"""Offline Chrome smoke test. Pass --app after the bundled CLI path to test launch via SSH."""

import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

if not __debug__:
    raise SystemExit("Run with assertions enabled")
cli = Path(sys.argv[1]).resolve()
mode = "--app" if "--app" in sys.argv[2:] else "--local"
name = "桌面自动化"
details = "Rust 与 Flutter\n支持中文、换行和 emoji 🚀" + "性能验证" * 75
title = f"Pilot Offline Form {time.time_ns()}"
with tempfile.TemporaryDirectory() as tmp:
    page = Path(tmp) / "form.html"
    page.write_text(
        f"""<!doctype html><meta charset="utf-8"><title>{title}</title>
<style>body{{margin:60px}}input,textarea,button{{display:block;width:500px;margin:12px;padding:8px}} textarea{{height:150px}}</style>
<h1>离线表单</h1>{'<div role="group" aria-label="panel">' * 30}
<input aria-label="名称" id="n"><textarea aria-label="说明" id="d"></textarea>
<div contenteditable="true" role="textbox" aria-label="富文本" id="rich" style="min-height:24px;border:1px solid"></div>
<input type=password aria-label="Protected" value="secret-fixture">
<input aria-label="已有" id="existing" value="keep"><textarea aria-label="原文" id="original">旧段落</textarea><button id="save">提交</button><p id="receipt">等待</p><button onclick="location.hash='other'">切换页面</button>
{"</div>" * 30}
<script>let edits=new Set(),count=0;
document.oninput=e=>{{edits.add(e.target.id);if(e.target===rich && rich.innerText==="更新后🚀")edits.add("updated")}};
save.onclick=()=>receipt.textContent=(++count===1 && existing.value==="新项目" && original.value==="新第一行\\n新第二行" && edits.has("existing") && edits.has("original") && n.value==={json.dumps(name)} &&
d.value==={json.dumps(details)} && edits.has('n') && edits.has('d') && edits.has('updated') && rich.innerText==='更新后🚀')?'提交成功':'核对失败 '+Array.from(edits).join(',')+' '+JSON.stringify(rich.innerText);
</script>""",
        encoding="utf-8",
    )
    subprocess.run(["open", "-a", "Google Chrome", str(page)], check=True)
    time.sleep(1.8)
    windows = json.loads(subprocess.check_output([cli, mode, "list_windows"]))
    matches = [
        w
        for w in windows.get("windows", [])
        if title in w["title"] and w["app"] == "Google Chrome"
    ]
    assert len(matches) == 1, (len(matches), windows.get("error"))
    window = matches[0]
    print("size", window["rect"][2:])

    def start(write):
        return subprocess.Popen(
            [
                cli,
                mode,
                "web",
                str(window["xid"]),
                *(["--write"] if write else []),
                "session",
            ],
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )

    def send(op, **data):
        print(json.dumps({"op": op, **data}), file=proc.stdin, flush=True)
        raw = proc.stdout.readline()
        assert raw and "secret-fixture" not in raw and "Protected" not in raw
        return json.loads(raw)

    def observe():
        r = send("observe")
        assert r["ok"], r.get("error")
        return r["frame"], {row["name"]: row for row in r["controls"]}

    with start(False) as proc:
        frame, rows = observe()
        print([(k[:18], v["role"], v["actions"]) for k, v in rows.items()][:12])
        assert (
            send("set_text", frame=frame, id=rows["名称"]["id"], value=name)["error"]
            == "read_only"
        )
        proc.stdin.close()

    def script(steps, receipt=None):
        task = {"anchor": "离线表单", "steps": steps}
        if receipt:
            task["receipt"] = receipt
        return json.loads(
            subprocess.check_output(
                [cli, mode, "web", str(window["xid"]), "--write", "script"],
                input=json.dumps(task).encode(),
                timeout=24,
            )
        )

    change = {
        "op": "replace_text",
        "name": "已有",
        "expected": "keep",
        "value": "新项目",
    }
    assert script([{**change, "expected": "wrong"}])["error"] == "stale_controls"
    result = script(
        [
            change,
            {
                "op": "replace_text",
                "name": "原文",
                "expected": "旧段落",
                "value": "新第一行\n新第二行",
            },
        ]
    )
    print("replace", result)
    assert result["ok"] and result["completed"] == 2
    assert script([change])["error"] == "stale_controls"
    with start(True) as proc:
        for label, value, expected in [
            ("名称", "a\nb", "invalid_text"),
            ("已有", "replace", "stale_controls"),
            ("名称", name, None),
            ("说明", details, None),
            ("富文本", "中文富文本支持连续输入二十个以上的汉字与符号🚀", None),
        ]:
            frame, rows = observe()
            reply = send(
                "insert_text" if label == "富文本" else "set_text",
                frame=frame,
                id=rows[label]["id"],
                value=value,
            )
            print(label, reply)
            assert reply.get("error") == expected and (expected or reply["verified"])
            assert (
                send("set_text", frame=frame, id=rows[label]["id"], value=value)[
                    "error"
                ]
                == "expired_frame"
            )
        frame, rows = observe()
        updated = send(
            "replace_input",
            frame=frame,
            id=rows["富文本"]["id"],
            expected="中文富文本支持连续输入二十个以上的汉字与符号🚀",
            value="更新后🚀",
        )
        print("rich replacement", updated)
        assert updated["verified"]
        proc.stdin.close()
    submit = [{"op": "invoke", "name": "提交"}]
    result = script(submit, "提交成功")
    print("submit", result)
    assert result["ok"] and result["completed"] == 1
    assert script(submit, "提交成功")["error"] == "already_satisfied"
    with start(True) as proc:
        _, rows = observe()
        assert "提交成功" in rows, list(rows)[:10]
        assert send("handoff")["revoked"]
        assert send("observe")["error"] == "stopped"
        proc.stdin.close()
    with start(True) as proc:
        frame, rows = observe()
        assert send("invoke", frame=frame, id=rows["切换页面"]["id"])["posted"]
        time.sleep(0.35)
        assert send("observe")["error"] == "window_changed"
        proc.stdin.close()
    print("PASS")
