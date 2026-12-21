"""One SSH session, no remote files. Accept only known loopback services."""

import http.client
import json
import sys

ports = {"qwen3-vl-8b": 8081, "coder390": 8103}
connections = {}


def actions(reply):
    """Frame SSE deltas as complete lines. Only commit the tail on normal stop."""
    pending = ""
    stopped = False
    for raw in reply:
        if not raw.startswith(b"data:"):
            continue
        data = raw[5:].strip()
        if data == b"[DONE]":
            if not stopped:
                break
            if pending.strip():
                yield pending
            return
        event = json.loads(data)
        if "error" in event:
            raise RuntimeError("model stream failed")
        for choice in event.get("choices", []):
            if stopped:
                raise RuntimeError("output after stop")
            pending += choice.get("delta", {}).get("content") or ""
            while "\n" in pending:
                line, pending = pending.split("\n", 1)
                if line.strip():
                    yield line
            reason = choice.get("finish_reason")
            if reason:
                if reason != "stop":
                    raise RuntimeError("truncated action stream")
                stopped = True
    raise RuntimeError("incomplete action stream")


def infer(item):
    model = item.get("model", "qwen3-vl-8b")
    if model not in connections:
        connections[model] = http.client.HTTPConnection(
            "127.0.0.1", ports[model], timeout=8
        )
    conn = connections[model]
    if "video" in item:
        if model != "coder390":
            raise ValueError("video requires coder390")
        content = [
            {
                "type": "video_url",
                "video_url": {"url": "data:video/mp4;base64," + item["video"]},
            }
        ]
    else:
        content = [
            {"type": "image_url", "image_url": {"url": "data:image/png;base64," + png}}
            for png in [*item.get("context", []), item["png"]]
        ]
    content.append({"type": "text", "text": item["prompt"]})
    body = {
        "model": model,
        "temperature": 0,
        "max_tokens": item.get("max_tokens", 64),
        "messages": [{"role": "user", "content": content}],
    }
    if model == "coder390":
        if item.get("grammar"):
            body["structured_outputs"] = {"regex": item["grammar"]}
        body["chat_template_kwargs"] = {"enable_thinking": False}
    if item.get("stream_actions"):
        body["stream"] = True
    conn.request(
        "POST",
        "/v1/chat/completions",
        json.dumps(body),
        {"Content-Type": "application/json"},
    )
    reply = conn.getresponse()
    if reply.status != 200:
        raise RuntimeError("BW model HTTP " + str(reply.status))
    if item.get("stream_actions"):
        for action in actions(reply):
            print(json.dumps({"action": action}), flush=True)
        # Drain the final SSE separator and chunk terminator for HTTP reuse.
        reply.read()
        return {"end": True}
    result = json.load(reply)
    choice = result["choices"][0]
    if choice.get("finish_reason") == "length":
        raise RuntimeError("truncated BW output")
    return {
        "text": choice["message"]["content"],
        "tokens": result.get("usage", {}).get("total_tokens"),
    }


if __name__ == "__main__":
    for line in sys.stdin:
        print(json.dumps(infer(json.loads(line))), flush=True)
