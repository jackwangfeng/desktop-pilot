#!/bin/bash
# Start the requested observer on the configured BW host and warm it up.
set -eu
case "${1:-}" in joy|mini|joyact|miniact) ;; *) echo "Usage: $0 joy|mini|joyact|miniact" >&2;exit 2;; esac
ssh -T -oBatchMode=yes bw bash -s -- "$1" <<'REMOTE'
set -eu
cd "$HOME/desktop-pilot-live"
exec 9>"$1.start.lock"
flock -w 90 9
if [ ! -S "$1.sock" ]; then
    if [ "$(nvidia-smi -i 0 --query-gpu=memory.free --format=csv,noheader,nounits)" -lt 23552 ];then
        echo "Insufficient free VRAM on GPU 0" >&2;exit 1
    fi
    bash start.sh "$1" 9>&-
    for i in $(seq 1 90);do
        if [ -S "$1.sock" ];then break;fi
        if ! kill -0 "$(cat "$1.pid")" 2>/dev/null;then tail -c 600 "$1.log" >&2; exit 1;fi
        sleep 1
    done
fi
python3 - "$1" <<'PY'
import base64,io,socket,sys,json
from PIL import Image
b=io.BytesIO()
Image.new("RGB",(384,288),"blue").save(b,"PNG")
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(15)
    s.connect(sys.argv[1]+".sock")
    s.sendall(json.dumps(dict(png=base64.b64encode(b.getvalue()).decode(),question="What color? A: red B: blue C: yellow")).encode()+b"\n")
    result=json.loads(s.makefile("rb").readline())
    if not result['after']: raise SystemExit("empty KV cache")
    print(sys.argv[1],result)
PY
REMOTE
