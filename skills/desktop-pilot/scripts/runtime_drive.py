"""Full-duplex NDJSON bridge for a local model. Only the first line defines scope."""
import json
import os
import select
import sys
import time


def command(line, queue, count, index):
    item = json.loads(line)
    if item == {"pause": True} and item.get("pause") is True:
        return dict(op="queue_cancel", queue=queue)
    if item == {"finish": True} and item.get("finish") is True and index == count:
        return dict(op="queue_finish", queue=queue)
    if (item == {"select": index} and type(item["select"]) is int and index < count):
        return dict(op="queue_push", queue=queue, index=index)
    raise ValueError("invalid_proposal")


def drive(query, emit):
    """Read initial scope from a trusted launcher. No arbitrary tools or model URLs."""
    fd = sys.stdin.fileno()
    data = bytearray()
    queue = None
    subscribed = False
    finished = False
    terminal = False
    try:
        while b"\n" not in data:
            part = os.read(fd, 32769)
            if not part or len(data) + len(part) > 32768:
                raise ValueError("invalid_scope")
            data.extend(part)
        first, _, data = data.partition(b"\n")
        config = json.loads(first)
        if not isinstance(config, dict) or set(config) - {"view", "steps", "expect", "streams", "max_fps"}:
            raise ValueError("invalid_scope")
        steps = config.get("steps")
        if not isinstance(steps, list) or not 1 <= len(steps) <= 8:
            raise ValueError("invalid_steps")
        streams = config.pop("streams", ["state", "events"])
        fps = config.pop("max_fps", 2)
        if not isinstance(streams, list) or "state" not in streams:
            raise ValueError("state_required")
        result = query(dict(op="subscribe", streams=streams, max_fps=fps))
        if not result.get("ok"):
            return emit(result)
        subscribed = True
        result = query(dict(op="queue_start", **config))
        if not result.get("ok"):
            return emit(result)
        queue = result["queue"]
        emit(dict(ok=True, queue=queue, choices=[
            dict(index=i, id=s["id"], action=s["action"]) for i, s in enumerate(steps)
        ]))
        index = 0
        deadline = time.monotonic() + 32
        next_sample = 0
        while time.monotonic() < deadline:
            # Consume a complete proposal before the next observation. Never join
            # partial JSON to a previous action or treat prose as a command.
            if not finished and b"\n" in data:
                line, _, data = data.partition(b"\n")
                req = command(line, queue, len(steps), index)
                reply = query(req)
                if not reply.get("ok"):
                    return emit(reply)
                if req["op"] == "queue_cancel":
                    terminal = True
                    return emit(reply)
                if req["op"] == "queue_finish":
                    finished = True
                else:
                    index += 1
                emit(reply)
                continue
            now = time.monotonic()
            if now >= next_sample:
                obs = query(dict(op="sample", inline=True))
                if not obs.get("ok"):
                    return emit(obs)
                if obs.get("ready"):
                    scheduler = obs["state"].get("scheduler") or {}
                    if scheduler.get("queue") != queue:
                        raise ValueError("session_changed")
                    terminal = scheduler.get("status") in ("complete", "stopped")
                    emit(obs)
                    if terminal:
                        return 0 if scheduler["status"] == "complete" else 1
                next_sample = time.monotonic() + max(.01, obs.get("retry_ms", 1000/fps)/1000)
            wait = max(0, min(.1, next_sample-time.monotonic()))
            if finished:
                time.sleep(wait)
            elif select.select([fd], [], [], wait)[0]:
                part = os.read(fd, 4096)
                if not part or len(data)+len(part)>8192:
                    raise ValueError("stream_closed")
                data.extend(part)
        raise ValueError("stream_timeout")
    except (ValueError, RecursionError, KeyError, TypeError, OSError):
        return emit(dict(ok=False, error="drive_interrupted",
                         next="Read runtime_state. Do not replay."))
    finally:
        if queue and not terminal:
            query(dict(op="queue_cancel", queue=queue))
        if subscribed:
            query(dict(op="unsubscribe"))
