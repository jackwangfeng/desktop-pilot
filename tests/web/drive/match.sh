#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
if [[ ${1:-} != --consent-xvfb-bw ]]; then
    echo 'This test sends isolated Xvfb public browser frames to BW and allows Drive input there. Pass --consent-xvfb-bw to agree.' >&2
    exit 2
fi
shift
[[ $(git -C target/freefall-upstream rev-parse HEAD) == 67d375713405aab12cea4bc5eadab121d822af71 ]]
git -C target/freefall-upstream diff --quiet HEAD -- clients src
cargo build --manifest-path target/freefall-upstream/clients/Cargo.toml --release --locked -p freefall-linux
libs=target/freefall-upstream/clients/target/release/deps
rustc --edition=2024 -O tests/web/drive/xvfb.rs -L dependency="$libs" --extern freefall_linux=$(ls "$libs"/libfreefall_linux-*.rlib|head -1) --extern freefall_client_core=$(ls "$libs"/libfreefall_client_core-*.rlib|head -1) -o target/drive-xvfb
out=$(mktemp -d "$PWD/target/drive.XXXXXX")
echo "$out"
repo="$PWD/target/freefall-upstream"
export PYTHONPATH="$PWD/tests/web:$PWD/scripts:$PWD/src:$PWD/tests/office:$repo/src" PYTHONDONTWRITEBYTECODE=1 LC_ALL=C.UTF-8
export PILOT=$PWD/target/release/desktop-pilot
py=$PWD/target/ff-env/bin/python
source scripts/bw-tunnel.sh
brain=
trap 'kill "$tunnel" ${brain:+"$brain"} 2>/dev/null || true' EXIT
for i in {1..20};do
  if curl -q -fs --max-time 2 --noproxy '*' http://127.0.0.1:"$port"/v1/models |grep -q coder390;then break;fi
  sleep 0.4
done
kill -0 "$tunnel"
export FREEFALL_REASONING_EFFORT=none
export FREEFALL_VLLM_BASE_URL=http://127.0.0.1:$port/v1
export FF_PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
export FREEFALL_OWNER_TOKEN=$(python3 -c 'import secrets;print(secrets.token_hex(32))')
export FREEFALL_OWNER_BRAIN="ws://127.0.0.1:$FF_PORT/v1/session"
mkdir "$out/home"
HOME="$out/home" "$py" -u -m freefall serve --host 127.0.0.1 --port "$FF_PORT" --provider vllm:coder390 --decider local --runs-dir "$out/runs" >"$out/brain.log" 2>&1 &
brain=$!
sleep 2
kill -0 "$brain"
run(){
    export RUN="$out/$1"
    mkdir "$RUN"
    env -u WAYLAND_DISPLAY XDG_SESSION_TYPE=x11 xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    exec target/ff-env/bin/python -u tests/web/drive/run.py "$1"' sh "$1" >"$RUN.log" 2>&1
    tail -1 "$RUN.log"
}
if (( $#==0 ));then set -- calc length wiki date temp map python theme;fi
jobs=()
for task in "$@";do
    [[ $task =~ ^[a-z]+$ ]]
    run "$task" &
    jobs+=("$!")
    sleep 0.4
    if ((${#jobs[@]}==3));then
        for job in "${jobs[@]}";do wait "$job";done
        jobs=()
    fi
done
for job in "${jobs[@]}";do wait "$job";done
"$py" tests/web/drive/score.py "$out" docs/freefall-2026-12-23.csv
