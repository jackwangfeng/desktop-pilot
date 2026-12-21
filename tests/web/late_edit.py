"""Live-model Chrome smoke test. The first edit disappears after one second."""

import asyncio
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import sys
from threading import Thread

from sites import CASES, test


class Form(BaseHTTPRequestHandler):
    def do_GET(self):
        page = b"""<!doctype html><title>Notes</title>
        <style>body,textarea{font:24px system-ui;margin:2em}</style>
        <label>Draft notes<textarea rows="5" cols="30"></textarea></label>
        <script>
        const box=document.querySelector('textarea');
        let reset=false;
        box.addEventListener('input',()=>{
          if(reset)return;
          reset=true;
          setTimeout(()=>{box.value=''},1000);
        });
        </script>"""
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(page)


def main():
    folder = Path(os.environ["RUN"])
    result = {
        "task": "late_edit",
        "engine": "dp",
        "tables": [],
        "steps": [],
        "samples": [],
        "verified": False,
    }
    with ThreadingHTTPServer(("127.0.0.1", 0), Form) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        CASES["late_edit"] = (
            f"http://127.0.0.1:{server.server_port}/",
            "Type Cedar lake into Draft notes. Leave the text there without submitting.",
            "document.querySelector('textarea').value==='Cedar lake'",
        )
        try:
            asyncio.run(test("late_edit", "dp", sys.argv[1], folder, result))
        finally:
            server.shutdown()
            (folder / "result.json").write_text(json.dumps(result, indent=2))
    print(result["status"], result["samples"], result.get("checks"))
    assert result["verified"] and result["status"] == "done"
    assert [state for _, state in result["samples"]] == [False, True, False, True]
    assert len(result["steps"]) == 2 and result["steps"][1]["restore"]


if __name__ == "__main__":
    main()
