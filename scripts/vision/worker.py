"""Single-client, GPU-resident desktop observer with per-session visual KV."""

import base64
import io
import json
import os
import socket
import sys
import time
import traceback

import torch
from PIL import Image
from transformers import AutoModel, AutoProcessor, DynamicCache

direct = sys.argv[1] in ("joyact", "miniact")
joy = sys.argv[1] in ("joy", "joyact")
path = "/data/models/" + ("JoyAI-VL-Interaction" if joy else "MiniCPM-o-4_5")
kw = {
    "torch_dtype": torch.bfloat16,
    "attn_implementation": "sdpa",
    "device_map": "cuda:0",
}
if joy:
    from transformers import Qwen3VLForConditionalGeneration

    proc = AutoProcessor.from_pretrained(path)
    model = Qwen3VLForConditionalGeneration.from_pretrained(path, **kw).eval()
else:
    model = AutoModel.from_pretrained(
        path,
        trust_remote_code=True,
        init_vision=True,
        init_audio=False,
        init_tts=False,
        **kw,
    ).eval()
    model.prepare_processor()
print("loaded", torch.cuda.memory_allocated())
tok = (proc if joy else model.processor).tokenizer


class Session:
    def __init__(self):
        self.kv = DynamicCache()
        self.pos = 0
        self.frames = 0

    def decide(self, prompt, emit=None, flat=False):
        length = self.kv.get_seq_length()
        if not length:
            raise ValueError("no screen")
        t = time.perf_counter()
        prefix = '["' if flat else ""
        q = tok(
            "\n" + prompt + "<|im_end|>\n<|im_start|>assistant\n"
            + ("" if joy else "<think>\n\n</think>\n\n")
            + prefix,
            return_tensors="pt",
            add_special_tokens=False,
        ).input_ids.cuda()
        pos = self.pos
        ids = []
        sent = 0
        try:
            for _ in range(36):
                if joy:
                    positions = (
                        torch.arange(pos, pos + q.shape[1], device="cuda")
                        .view(1, 1, -1)
                        .expand(3, 1, -1)
                    )
                    out = model(
                        input_ids=q,
                        position_ids=positions,
                        past_key_values=self.kv,
                        use_cache=True,
                        logits_to_keep=1,
                    )
                else:
                    out = model.llm(input_ids=q, past_key_values=self.kv, use_cache=True)
                pos += q.shape[1]
                q = out.logits[:, -1].argmax(-1, keepdim=True)
                idx = q.item()
                if idx in (tok.eos_token_id, tok.convert_tokens_to_ids("<|im_end|>")):
                    break
                ids.append(idx)
                text = prefix + tok.decode(ids)
                if emit is None:
                    if text.rstrip().endswith("]"):
                        if flat:
                            try:
                                json.loads(text)
                            except ValueError:
                                continue
                        break
                else:
                    while "\n" in text[sent:]:
                        end = text.index("\n", sent)
                        line = text[sent:end].strip()
                        if line:
                            emit(line)
                        sent = end + 1
            else:
                if emit is not None:
                    raise RuntimeError("truncated action plan")
            if emit is not None:
                tail = tok.decode(ids)[sent:].strip()
                if tail:
                    emit(tail)
        finally:
            self.kv.crop(length)
        return {
            "text": prefix + tok.decode(ids),
            "tokens": len(ids),
            "cache": length,
            "ms": round((time.perf_counter() - t) * 1000, 1),
        }

    def step(self, image, question):
        t = time.perf_counter()
        reset = self.frames >= 12
        if reset:
            self.__init__()
        before = self.kv.get_seq_length()
        start = "<|im_start|>user\n" if not before else "\n"
        if joy:
            batch = proc(
                text=start + "<|vision_start|><|image_pad|><|vision_end|>",
                images=image,
                return_tensors="pt",
            ).to("cuda")
            pos, _ = model.model.get_rope_index(batch.input_ids, batch.image_grid_thw)
            pos += self.pos
            self.pos = int(pos.max()) + 1
            model(
                **{k: v for k, v in batch.items() if k != "attention_mask"},
                position_ids=pos,
                past_key_values=self.kv,
                use_cache=True,
                logits_to_keep=1,
            )
        else:
            batch = model.processor(
                [start + "<image>./</image>"],
                [[image]],
                [[]],
                max_slice_nums=1,
                use_image_id=False,
                return_tensors="pt",
                add_special_tokens=not before,
            ).to("cuda")
            emb, _ = model.get_vllm_embedding(batch)
            model.llm(inputs_embeds=emb, past_key_values=self.kv, use_cache=True)
        self.frames += 1
        length = self.kv.get_seq_length()
        assert length > before
        torch.cuda.synchronize()
        t1 = time.perf_counter()
        answer = None
        if question:
            q = tok(
                question
                + "\nAnswer with only A, B or C.<|im_end|>\n<|im_start|>assistant\n"
                + ("" if joy else "<think>\n\n</think>\n\n"),
                return_tensors="pt",
                add_special_tokens=False,
            ).input_ids.cuda()
            if joy:
                pos = (
                    torch.arange(self.pos, self.pos + q.shape[1], device="cuda")
                    .view(1, 1, -1)
                    .expand(3, 1, -1)
                )
                out = model(
                    input_ids=q,
                    position_ids=pos,
                    past_key_values=self.kv,
                    use_cache=True,
                    logits_to_keep=1,
                )
            else:
                out = model.llm(input_ids=q, past_key_values=self.kv, use_cache=True)
            ids = [tok.encode(x, add_special_tokens=False)[0] for x in "ABC"]
            answer = "ABC"[out.logits[0, -1, ids].argmax().item()]
            # Questions never enter the next frame's context.
            self.kv.crop(length)
        return {
            "answer": answer,
            "before": before,
            "after": length,
            "reset": reset,
            "prefill_ms": round((t1 - t) * 1000, 1),
            "ms": round((time.perf_counter() - t) * 1000, 1),
        }


@torch.inference_mode()
def serve():
    os.umask(0o077)
    addr = sys.argv[1] + ".sock"
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(addr)
        try:
            server.listen(2)
            server.settimeout(3600)
            while True:
                try:
                    conn, _ = server.accept()
                except TimeoutError:
                    return
                with conn, conn.makefile("rb") as reader:
                    conn.settimeout(60)
                    s = Session()
                    frame_turn = None
                    try:
                        while line := reader.readline(2**21):
                            msg = json.loads(line)
                            if msg.get("reset"):
                                frame_turn = None
                                s = Session()
                            if direct and "prompt" in msg:
                                if "turn" in msg and (not frame_turn or msg["turn"] != frame_turn):
                                    raise ValueError("unbound decision")
                                frame_turn = None
                                if msg.get("stream_actions"):

                                    def emit(line, conn=conn):
                                        conn.sendall(
                                            json.dumps({"action": line}).encode()
                                            + b"\n"
                                        )

                                    out = s.decide(msg["prompt"][:4096], emit)
                                    out["end"] = True
                                else:
                                    out = s.decide(msg["prompt"][:4096], flat=msg.get("flat") is True)
                                if "turn" in msg:
                                    out["turn"] = msg["turn"]
                                conn.sendall(json.dumps(out).encode() + b"\n")
                                continue
                            with Image.open(
                                io.BytesIO(base64.b64decode(msg["png"])),
                                formats=["PNG"],
                            ) as im:
                                if im.size != (384, 288) and not (
                                    direct and im.width <= 1024 and im.height <= 768
                                ):
                                    raise ValueError(im.size)
                                out = s.step(
                                    im.convert("RGB"), msg.get("question", "")[:512]
                                )
                            if "turn" in msg:
                                frame_turn = out["turn"] = msg["turn"]
                            conn.sendall(json.dumps(out).encode() + b"\n")
                    except (
                        OSError,
                        ValueError,
                        RuntimeError,
                        KeyError,
                        TypeError,
                        AttributeError,
                        IndexError,
                    ):
                        traceback.print_exc()
                    finally:
                        del s
        finally:
            os.unlink(addr)


serve()
