#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ ${1:-} == --consent-xvfb-bw ]] || exit 2
shift
cargo build --release --locked -p pilot-core -p pilot-web -p pilot-agent --lib --bin pilot-cli --bin pilot-agent
[[ $(git -C target/freefall-upstream rev-parse HEAD) == 67d375713405aab12cea4bc5eadab121d822af71 ]]
git -C target/freefall-upstream diff --quiet HEAD -- clients src
cargo build --manifest-path target/freefall-upstream/clients/Cargo.toml --release --locked -p freefall-linux
libs=target/freefall-upstream/clients/target/release/deps
rustc --edition=2024 -O tests/web/drive/xvfb.rs -L dependency="$libs" --extern freefall_linux=$(ls "$libs"/libfreefall_linux-*.rlib|head -1) --extern freefall_client_core=$(ls "$libs"/libfreefall_client_core-*.rlib|head -1) -o target/drive-xvfb
out=$(mktemp -d "$PWD/target/flow.XXXXXX")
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
export BW_PORT="$port"
trial() {
    export RUN="$out/$1-$2-$3"
    mkdir -m 700 "$RUN"
    local -a guard=()
    if [[ $3 == drive ]];then guard=(flock "$PWD/target/ff-drive-lab.lock");fi
    "${guard[@]}" env -u WAYLAND_DISPLAY XDG_SESSION_TYPE=x11 xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    exec dbus-run-session -- /usr/bin/python3 -u tests/flows/trial.py "$@"' sh "$@" >"$RUN.log" 2>&1
    grep "^$1 $2 $3 " "$RUN.log" || tail -3 "$RUN.log"
}
series() {
    trial "$1" learn learn
    trial "$1" learn drive
    for v in new layout; do
        trial "$1" "$v" replay
        trial "$1" "$v" fresh
        trial "$1" "$v" drive
    done
}
if (( $#==0 ));then set -- single form rename order menu transfer;fi
jobs=()
for name in "$@"; do
    [[ $name =~ ^(single|form|rename|order|menu|transfer)$ ]]
    series "$name" &
    jobs+=("$!")
    if (("${#jobs[@]}"==2));then
        for job in "${jobs[@]}";do wait "$job";done
        jobs=()
    fi
done
for job in "${jobs[@]}"; do wait "$job";done
python3 tests/flows/score.py "$out" "$@"
