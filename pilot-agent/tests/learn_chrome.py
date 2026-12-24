"""Isolated Chrome fixture. Only this private loopback lab has the DOM adapter."""

import argparse
import asyncio
import json
import tempfile
from pathlib import Path

from chrome import chrome
from native_core import Core

HTML = """<!doctype html><html lang="en"><meta charset="utf-8"><title>Draft lab</title>
<style>body{font:20px system-ui;background:#f6f8fc;color:#153642;margin:60px}
input,button{display:block;font:inherit;padding:12px;margin:20px 0;width:520px}
button{background:#12624e;color:white}</style>
<h1>Private draft lab</h1><input aria-label="Title" placeholder="Title">
<input aria-label="Body" placeholder="Body"><button>Preview</button><output>Waiting</output>
<script>
window.receipts=[];
document.querySelector('button').onclick=()=>{
 const record=Object.fromEntries([...document.querySelectorAll('input')].map(n=>[n.ariaLabel,n.value]));
 receipts.push(record);
 document.querySelector('output').textContent='Verified';
};
</script></html>"""


async def page(_reader, writer):
    try:
        await _reader.readuntil(b"\r\n\r\n")
    except asyncio.IncompleteReadError:
        writer.close()
        return
    writer.write(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n"
        + HTML.encode()
    )
    await writer.drain()
    writer.close()


async def serve(reader, writer, read, cdp, url):
    core = Core(True)
    try:
        while line := await reader.readline():
            req = json.loads(line)
            snapshot = await read("""({url:location.href,controls:[...document.querySelectorAll('h1,input,button,output')].map((n,i)=>({
            id:String(i), name:n.ariaLabel||n.textContent,enabled:!n.disabled,
            role:{H1:'heading',INPUT:n.dataset.role||'entry',BUTTON:'button',OUTPUT:'status'}[n.tagName],
            actions:n.tagName==='INPUT'?['set_text']:n.tagName==='BUTTON'?['invoke']:[]}))})""")
            if snapshot["url"] != url:
                break
            state = {
                "window": {"title": "Draft lab", "xid": 1, "rect": [0, 0, 1024, 768]},
                "controls": snapshot["controls"],
            }
            try:
                if req == {"op": "live", "controls_only": True}:
                    reply = core.process({"op": "observe"}, state=state)
                    reply["controls_only"] = True
                else:
                    action = core.process(req, state=state)
                    assert action["execute"]
                    index = int(action["id"])
                    target = (
                        f"document.querySelectorAll('h1,input,button,output')[{index}]"
                    )
                    if action["op"] == "set_text":
                        assert await read(
                            f"(()=>{{const n={target}; if(n.value)return false; n.focus();return document.activeElement===n;}})()"
                        )
                        await cdp("Input.insertText", text=action["value"])
                    else:
                        assert (
                            action["op"] == "invoke"
                            and await read(target + ".textContent") == "Preview"
                        )
                        await read(target + ".click()")
                    reply = {"ok": True}
            except ValueError as error:
                reply = {"ok": False, "error": str(error)}
            writer.write(json.dumps(reply).encode() + b"\n")
            await writer.drain()
    finally:
        writer.close()


async def exercise(folder, port, catalog):
    web = await asyncio.start_server(page, "127.0.0.1", 0)
    url = f"http://127.0.0.1:{web.sockets[0].getsockname()[1]}/"
    async with web, chrome(url, extra_args=("--password-store=basic",)) as (read, cdp):
        sock = folder / "local.sock"
        agent = "target/release/pilot-agent"
        plan = folder / "skill.json"
        task = folder / "task.json"
        values = folder / "values.json"
        model = folder / "teacher.json"
        async with await asyncio.start_unix_server(
            lambda r, w: serve(r, w, read, cdp, url), sock
        ):
            for i in range(7 if catalog else 5):
                fields = {"Title": f"Morning {i}", "Body": f"Weather report {i + 701}"}
                task.write_text(
                    json.dumps(
                        {
                            "goal": f'Fill Title with exactly "{fields["Title"]}", then Body with exactly "{fields["Body"]}", then press Preview once.',
                            "allow": {"set_text": list(fields), "invoke": ["Preview"]},
                            "expect": {"name": "Verified", "role": "status"},
                        }
                    )
                )
                values.write_text(json.dumps(fields))
                mode = [
                    model,
                    "--auto-skill",
                    plan,
                    "heading",
                    "Private draft lab",
                    values,
                ]
                if catalog:
                    mode = [model, "--skills", folder / "library", values, "--repair"]
                if not i or (catalog and i == 4):
                    actions = [
                        {"op": "set_text", "name": k, "value": v}
                        for k, v in fields.items()
                    ] + [{"op": "invoke", "name": "Preview"}]
                    provider = (
                        {"provider": "openai", "model": "coder390", "port": port}
                        if port
                        else {"provider": "replay", "actions": actions}
                    )
                    model.write_text(json.dumps(provider))
                if i:
                    await read("""(()=>{const [a,b]=document.querySelectorAll('input');a.value=b.value='';
                    a.before(b);document.querySelector('output').textContent='Waiting';
                    document.body.style.marginLeft=(parseInt(getComputedStyle(document.body).marginLeft)+35)+'px';})()""")
                if catalog and i == 4:
                    await read("document.querySelector('input').dataset.role='textbox'")
                negative = i == (6 if catalog else 4)
                if negative:
                    await read("document.querySelector('h1').textContent='Other lab'")
                child = await asyncio.create_subprocess_exec(
                    agent,
                    task,
                    *mode,
                    "--write",
                    "--socket",
                    sock,
                    stdout=asyncio.subprocess.PIPE,
                )
                data, _ = await asyncio.wait_for(child.communicate(), 65)
                result = json.loads(data)
                print(i, data.decode().strip(), flush=True)

                receipts = await read("receipts")
                if negative:
                    assert (
                        result["error"] == "skill_anchor_changed" and len(receipts) == i
                    )
                    assert await read(
                        "[...document.querySelectorAll('input')].every(n=>!n.value)"
                    )
                else:
                    assert (
                        result["ok"]
                        and len(receipts) == i + 1
                        and receipts[-1] == fields
                    )
                    expected = "learn" if not i else "repair" if i == 4 else "replay"
                    assert result["skill_mode"] == expected
                    if catalog:
                        assert result["skill_revision"] == (1 if i < 4 else 2)
                    if expected != "replay":
                        assert result["skill_saved"]
                        model.unlink()
                        plans = (
                            list((folder / "library").glob("*.json"))
                            if catalog
                            else [plan]
                        )
                        assert len(plans) == (2 if i == 4 else 1)
                        for path in plans:
                            assert all(
                                s not in path.read_text() for s in fields.values()
                            )
                            print(path.read_text(), flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int)
    p.add_argument("--catalog", action="store_true")
    args = p.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(exercise(Path(tmp), args.port, args.catalog))
