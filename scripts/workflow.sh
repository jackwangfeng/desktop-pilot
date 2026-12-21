#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z ${DISPLAY_PILOT_INSIDE:-} ]];then
    case ${1:-} in vnc|controls|live|live-mcp|docs) ;; *) echo "usage: $0 vnc | controls | live | live-mcp | docs MODULE [--interrupt]" >&2; exit 2;; esac
    if [[ $1 == live ]];then cargo build --locked --release -p pilot-core; else bash tests/office/match.sh --prepare >&2;fi
    export RUN=$(mktemp -d "$PWD/target/workflow.XXXXXX")
    echo "$RUN"
    export DISPLAY_PILOT_INSIDE=1
    exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" bash scripts/workflow.sh "$@"
fi
export DESKTOP_PILOT_XVFB="$DISPLAY" SAL_USE_VCLPLUGIN=gen
export PILOT="$PWD/target/release/desktop-pilot" PYTHONPATH="$PWD/scripts:$PWD/src:$PWD/tests/web:$PWD/tests/office:$PWD/target/freefall-upstream/src" PYTHONDONTWRITEBYTECODE=1
if [[ $1 != controls && $1 != live-mcp ]]; then
    source scripts/bw-tunnel.sh
fi
cleanup(){
    if [[ -n ${rec:-} ]];then kill -INT "$rec" 2>/dev/null || true; wait "$rec" || true;fi
    if [[ -n ${server:-} ]];then kill -TERM -- "-$server" 2>/dev/null || true;fi
    if [[ -n ${tunnel:-} ]]; then kill "$tunnel" 2>/dev/null || true; fi
}
trap cleanup EXIT
if [[ $1 != docs ]]; then
    mode=$1
    if [[ $mode == live-mcp ]];then mode=live;fi
    setsid xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" dbus-run-session -- bash tests/remote/server.sh "$mode" >"$RUN/server.log" 2>&1 &
    server=$!
    sock="$RUN/vnc.sock"
    if [[ $mode == live ]];then sock="$RUN/controls.sock";fi
    for i in {1..100}; do if [[ -S $sock ]];then break;fi;sleep .1;done
    test -S "$sock"
    runner=tests/remote/${1//-/_}.py
else
    runner=tests/journey/run.py
fi
python=target/ff-env/bin/python
if [[ $1 == live ]];then python=/usr/bin/python3;fi
shift
ffmpeg -nostdin -loglevel error -f x11grab -video_size 1024x768 -framerate 15 -i "$DISPLAY" -threads 2 -c:v libx264 -pix_fmt yuv420p "$RUN/demo.mp4" &
rec=$!
"$python" -u "$runner" "${port:-0}" "$@"
