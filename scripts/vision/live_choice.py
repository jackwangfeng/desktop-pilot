"""Bounded visual decisions for pilot-agent's stream provider and BW observer.

Only one request can be in flight. Keep observing through listen, then require
a new matching frame after the answer. Never queue old frames or retry writes.
The caller supplies a trusted question and a fixed map of allowed actions.
"""
import base64
import hashlib
import io
import json
import select
from time import monotonic

from PIL import Image


def packet(png):
    with Image.open(io.BytesIO(base64.b64decode(png, validate=True)), formats=["PNG"]) as im:
        if im.width > 3840 or im.height > 2160:
            raise ValueError("oversized observation")
        im = im.convert("RGB")
        im.thumbnail((384, 288))
        frame = Image.new("RGB", (384, 288), "white")
        frame.paste(im, ((384 - im.width) // 2, (288 - im.height) // 2))
        data = io.BytesIO()
        frame.save(data, "PNG")
        return base64.b64encode(data.getvalue()).decode()


def key(obs):
    view = dict(obs["observation"])
    del view["turn"]
    return hashlib.sha256(json.dumps([view, obs["png_base64"], obs["history"]],
                                     sort_keys=True).encode()).digest()


def receive(proc, timeout):
    if not select.select([proc.stdout], [], [], timeout)[0]:
        raise TimeoutError("stream timeout")
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError("stream closed")
    return json.loads(line)


def send(proc, data):
    print(json.dumps(data), file=proc.stdin, flush=True)


def operate(agent, worker, question, choices, *, keep=False, on_first=None):
    """For isolated test windows. No desktop text, control tree or values sent to BW."""
    pending = None
    decisions = []
    reads = stale = 0
    reset = True
    began = monotonic()
    while True:
        obs = receive(agent, 12)
        if obs.get("type") != "observation":
            return dict(ok=obs["ok"], error=obs.get("error"), elapsed_ms=obs["elapsed_ms"],
                        reads=reads, stale=stale, decisions=decisions)
        reads += 1
        action = {"op": "listen"}
        current = key(obs)
        if pending is None:
            at = monotonic()
            send(worker, dict(question=question, png=packet(obs["png_base64"]), reset=reset))
            pending = (current, at)
            changed = False
            if reads == 1 and on_first:
                on_first()
        source, at = pending
        changed |= source != current
        if monotonic() - at > 5:
            raise TimeoutError("BW answer timeout")
        if select.select([worker.stdout], [], [], 0.035)[0]:
            reply = receive(worker, 1)
            answer = reply["answer"]
            # Require a frame captured after the reply, even if the scene
            # appeared static throughout inference.
            send(agent, dict(turn=obs["observation"]["turn"], action=action))
            obs = receive(agent, 12)
            if obs.get("type") != "observation":
                return dict(ok=False, error=obs.get("error") or "session_ended", reads=reads,
                            stale=stale, decisions=decisions, elapsed_ms=obs.get("elapsed_ms"))
            reads += 1
            changed |= source != key(obs)
            metrics = (dict(api_ms=reply["api_ms"], confidence=reply["confidence"])
                       if "api_ms" in reply else
                       dict(before=reply["before"], after=reply["after"], gpu_ms=reply["ms"]))
            decisions.append(dict(choice=answer, discarded=changed, **metrics,
                                  validated_ms=round((monotonic()-at)*1000, 1)))
            pending = None
            reset = not keep
            if changed:
                stale += 1
                if stale >= 4:
                    action = {"op": "stop"}
            else:
                action = choices.get(answer, {"op": "stop"})
        if reads >= 55 or monotonic() - began > 10:
            action = {"op": "stop"}
        send(agent, dict(turn=obs["observation"]["turn"], action=action))
