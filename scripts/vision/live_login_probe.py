"""Synthetic login video benchmark. --connect bills one Live session per case."""
import argparse
import base64
import io
import json
import time

from PIL import Image, ImageDraw, ImageFont

if __package__:
    from .openai_live import MODEL, video_gate
else:
    from openai_live import MODEL, video_gate

CONDITION = (
    "The Chinese login form's verification code button has switched to a "
    "disabled resend countdown with remaining seconds. Do not delegate for "
    "the initial 获取验证码 button, focus, typing, loading or an error."
)
FONT = "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"


def frame(turn, case):
    image = Image.new("RGB", (768, 576), "#edf2fa")
    draw = ImageDraw.Draw(image)

    def label(x, y, text, size=22, color="#172338"):
        draw.text((x, y), text, fill=color, font=ImageFont.truetype(FONT, size, index=2), anchor="lm")

    draw.rounded_rectangle((90, 54, 678, 522), 20, "white")
    label(142, 115, "手机号登录", 34)
    label(142, 181, "手机号")
    draw.rounded_rectangle((142, 206, 626, 266), 8, "white", "#2466de" if 8 <= turn < 24 else "#bcc5d6", 2)
    label(160, 236, "请输入手机号" if turn < 8 else "*" * min(11, turn - 7), 21, "#647389")
    label(142, 302, "验证码")
    draw.rounded_rectangle((142, 326, 419, 386), 8, "white", "#bcc5d6", 2)
    status = "获取验证码"
    if turn >= 32 and case == "sent":
        status = f"{59 - (turn - 32) // 8}s 后重发"
    elif turn >= 32 and case == "error":
        label(142, 407, "发送失败，请稍后重试", 18, "#ae2121")
    elif case != "idle" and 24 <= turn < 32:
        status = "发送中…"
    active = status == "获取验证码"
    draw.rounded_rectangle((433, 326, 626, 386), 8, "#2466de" if active else "#e1e6ed")
    label(462, 356, status, 22, "white" if active else "#526178")
    draw.rounded_rectangle((142, 435, 626, 491), 8, "#2466de")
    label(358, 463, "登录", 23, "white")
    buf = io.BytesIO()
    image.save(buf, format="PNG")
    return base64.b64encode(buf.getvalue()).decode()


def trial(case):
    frames = [frame(i, case) for i in range(80)]
    stats = dict(case=case, sessions=0, frames=0)
    start = time.monotonic()
    with video_gate(MODEL, CONDITION, stats, diagnostics=True) as push:
        stats["setup_ms"] = round((time.monotonic() - start) * 1000)
        for i, png in enumerate(frames):
            if i == 32:
                onset = time.monotonic()
            if push(png, i):
                if i >= 32:
                    stats["signal_ms_from_change"] = round((time.monotonic() - onset) * 1000)
                break
            time.sleep(0.125)
    turn = stats.get("first_signal_turn")
    stats["matched"] = (turn is not None and turn >= 32) if case == "sent" else stats["signal_count"] == 0
    stats["transport_ok"] = bool(stats["encoded"] and stats["receiver_report"] and stats["closed"])
    return stats


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--connect", action="store_true", required=True)
    parser.add_argument("cases", nargs="+", choices=["sent", "error", "idle"])
    args = parser.parse_args()
    passed = True
    for case in args.cases:
        result = trial(case)
        print(json.dumps(result), flush=True)
        passed &= result["matched"] and result["transport_ok"]
    raise SystemExit(int(not passed))
