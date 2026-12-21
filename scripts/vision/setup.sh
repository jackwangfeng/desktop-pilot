#!/bin/bash
# BW-specific. Reuse installed CUDA wheels read-only. Keep separate Transformers versions.
set -eu
cd "$HOME/desktop-pilot-live"
export PATH="$HOME/.local/bin:$PATH" UV_NO_CONFIG=1
for spec in joy:4.57.6:0.22.2 mini:4.51.0:0.21.4; do
    IFS=: read -r name version tokenizer <<<"$spec"
    env="$name-venv"
    if [ ! -x "$env/bin/python" ];then uv venv --python ~/swift-env/bin/python "$env"; fi
    echo "$HOME/swift-env/lib/python3.10/site-packages" >"$env/lib/python3.10/site-packages/base.pth"
    uv pip install --python "$env/bin/python" --no-deps "transformers==$version" huggingface-hub==0.36.2 "tokenizers==$tokenizer" --index-url https://mirrors.aliyun.com/pypi/simple/
done
uv pip install --python mini-venv/bin/python --index-url https://mirrors.aliyun.com/pypi/simple/ librosa soundfile
