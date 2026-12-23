"""BW lab worker. Accept synthetic PNG frames only over stdin, no audio."""

import base64
import contextlib
import io
import json
import sys
import time
import urllib.request

from PIL import Image


def send(**msg):
    print(json.dumps(msg), file=sys.__stdout__, flush=True)


def main(model):
    paths = {
        "mini": "/data/models/MiniCPM-o-4_5",
        "venus": "/data/models/Realtime-Venus/Realtime-Venus-Omni",
    }
    if model in paths:
        import torch
        from transformers import AutoModel, DynamicCache

        torch.set_grad_enabled(False)
        net = AutoModel.from_pretrained(
            paths[model],
            trust_remote_code=True,
            local_files_only=True,
            init_audio=False,
            init_vision=True,
            init_tts=False,
            torch_dtype=torch.bfloat16,
            attn_implementation="sdpa",
            device_map="cuda:0",
        ).eval()
        net.prepare_processor()
        tok = net.processor.tokenizer
        ids = [tok.encode(x, add_special_tokens=False) for x in "ABC"]
        assert all(len(x) == 1 for x in ids)
        cache = None
    elif model != "coder390":
        raise ValueError(model)
    send(ready=model)
    for line in sys.stdin:
        msg = json.loads(line)
        text = msg["text"]
        png = msg["png"]
        t = time.monotonic()
        if model == "coder390":
            body = {
                "model": model,
                "messages": [
                    {
                        "role": "user",
                        "content": [
                            {
                                "type": "image_url",
                                "image_url": {"url": "data:image/png;base64," + png},
                            },
                            {"type": "text", "text": text},
                        ],
                    }
                ],
                "temperature": 0,
                "max_tokens": 8,
                "chat_template_kwargs": {"enable_thinking": False},
                "structured_outputs": {"choice": list("ABC")},
            }
            req = urllib.request.Request(
                "http://127.0.0.1:8103/v1/chat/completions",
                data=json.dumps(body).encode(),
                headers={"Content-Type": "application/json"},
            )
            with urllib.request.urlopen(req, timeout=10) as res:
                ans = json.load(res)["choices"][0]["message"]["content"].strip()
        else:
            if msg["reset"]:
                cache = DynamicCache()
            before = cache.get_seq_length()
            with Image.open(io.BytesIO(base64.b64decode(png)), formats=["PNG"]) as im:
                assert im.width <= 1024 and im.height <= 768
                start = "<|im_start|>user\n" if not before else "\n"
                batch = net.processor(
                    [start + "<image>./</image>"],
                    [[im.convert("RGB")]],
                    [[]],
                    max_slice_nums=1,
                    use_image_id=False,
                    return_tensors="pt",
                    add_special_tokens=not before,
                ).to("cuda")
            emb, _ = net.get_vllm_embedding(batch)
            net.llm(inputs_embeds=emb, past_key_values=cache, use_cache=True)
            length = cache.get_seq_length()
            assert length > before
            q = tok(
                "\n"
                + text
                + "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n",
                return_tensors="pt",
                add_special_tokens=False,
            ).input_ids.cuda()
            out = net.llm(input_ids=q, past_key_values=cache, use_cache=True)
            ans = "ABC"[out.logits[0, -1, [x[0] for x in ids]].argmax().item()]
            cache.crop(length)
        send(answer=ans, ms=round((time.monotonic() - t) * 1000, 1))


if __name__ == "__main__":
    with contextlib.redirect_stdout(sys.stderr):
        main(sys.argv[1])
