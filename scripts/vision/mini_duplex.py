"""MiniCPM-o 4.5 / Realtime-Venus-Omni: one JPEG/PNG and one second of PCM16 per JSONL message."""

import base64
import contextlib
import io
import json
import os
import sys
import time

import numpy as np
import torch
from PIL import Image
from transformers import AutoModel


def send(**msg):
    print(json.dumps(msg, ensure_ascii=False), file=sys.__stdout__, flush=True)


def prepare_batched(live, prompt):
    """Coalesce the MiniCPM-o or Venus text-only prefix, leaving suffix registration intact."""
    decoder = live.decoder
    count = len(
        live.tokenizer.encode("<|im_start|>system\n" + prompt, add_special_tokens=False)
    )
    original = decoder.feed
    pending = []

    def collect(embeds):
        if embeds.ndim != 2 or embeds.size(0) != 1:
            raise ValueError("unexpected prefix layout")
        pending.append(embeds)
        if len(pending) == count:
            decoder.feed = original
            original(torch.cat(pending, dim=0))

    decoder.feed = collect
    try:
        live.prepare(prefix_system_prompt=prompt)
        if len(pending) != count:
            raise ValueError("incomplete prefix")
    finally:
        decoder.feed = original


@torch.inference_mode()
def main():
    paths = {
        "mini": "/data/models/MiniCPM-o-4_5",
        "venus": "/data/models/Realtime-Venus/Realtime-Venus-Omni",
    }
    name = sys.argv[1]
    path = os.environ.get("PILOT_OMNI_PATH", paths[name])
    base = AutoModel.from_pretrained(
        path,
        trust_remote_code=True,
        init_vision=True,
        init_audio=True,
        init_tts=False,
        torch_dtype=torch.bfloat16,
        attn_implementation="sdpa",
        device_map="cuda:0",
        local_files_only=True,
    ).eval()
    # The published duplex factory initializes the vocoder even for text-only
    # output. Skip only its initializer on this private, non-speaking instance.
    base.init_tts = lambda **kwargs: None
    live = base.as_duplex(generate_audio=False)
    send(ready=True, model=name, gpu_mib=torch.cuda.memory_allocated() // 1048576)
    while line := sys.stdin.buffer.readline(8 * 1024 * 1024):
        if not line.endswith(b"\n"):
            raise ValueError("oversize")
        msg = json.loads(line)
        if "prompt" in msg:
            # prepare() resets the decoder but not the base audio KV cache.
            base.reset_session()
            if msg.get("batch_prefix"):
                prepare_batched(live, msg["prompt"])
            else:
                live.prepare(prefix_system_prompt=msg["prompt"])
            send(reset=True)
            continue
        pcm = np.frombuffer(base64.b64decode(msg["pcm"], validate=True), dtype="<i2")
        if len(pcm) != 16000:
            raise ValueError("expected 1 second of 16 kHz audio")
        frames = []
        if "png" in msg:
            with Image.open(
                io.BytesIO(base64.b64decode(msg["png"], validate=True))
            ) as image:
                if image.width > 1920 or image.height > 1200:
                    raise ValueError("oversize image")
                frames.append(image.convert("RGB"))
        start = time.monotonic()
        info = live.streaming_prefill(
            audio_waveform=pcm.astype(np.float32) / 32768,
            frame_list=frames,
            max_slice_nums=1,
        )
        if not info["success"]:
            raise RuntimeError(info.get("reasons"))
        result = live.streaming_generate(
            max_new_speak_tokens_per_chunk=20, decode_mode="greedy"
        )
        torch.cuda.synchronize()
        send(
            text=result["text"],
            listen=result["is_listen"],
            end=result["end_of_turn"],
            ms=round((time.monotonic() - start) * 1000, 1),
        )


if __name__ == "__main__":
    with contextlib.redirect_stdout(sys.stderr):
        main()
