#!/bin/bash
# Compare the upstream Freefall Brain and DesktopPilot on one private MCP workspace.
set -euo pipefail
cd "$(dirname "$0")/../.."
rev=67d375713405aab12cea4bc5eadab121d822af71
repo="$PWD/target/freefall-upstream"
mkdir -p target
if [[ ! -d $repo ]];then
    git clone --no-checkout https://github.com/walidboulanouar/freefall.git "$repo"
    git -C "$repo" checkout --detach "$rev"
fi
[[ $(git -C "$repo" rev-parse HEAD) == "$rev" ]] && git -C "$repo" diff --quiet HEAD -- src pyproject.toml || exit 2
uv venv --allow-existing --python 3.13 target/ff-env
uv pip install --python target/ff-env/bin/python -r "$repo/pyproject.toml" openpyxl==3.1.5
cargo build --release --locked
if [[ ${1:-} == --prepare ]]; then exit 0; fi
export PILOT="$PWD/target/release/desktop-pilot" PYTHONPATH="$PWD/scripts:$PWD/src:$PWD/tests/office:$repo/src" PYTHONDONTWRITEBYTECODE=1 LC_ALL=C.UTF-8
export RECORD=1
out=$(mktemp -d "$PWD/target/match.XXXXXX")
echo "$out"
port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
# Validate the SSH forward before opening any test page. Retry only setup.
pid=
close_forward(){
    if [[ -n $pid ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
        pid=
    fi
}
trap close_forward EXIT
for attempt in 1 2 3;do
    ssh -S none -N -oBatchMode=yes -oExitOnForwardFailure=yes -oConnectTimeout=6 -L "127.0.0.1:$port:127.0.0.1:8103" bw &
    pid=$!
    for poll in {1..30}; do
        kill -0 "$pid" 2>/dev/null || break
        if python3 - "$port" <<'READY'
import http.client, json, sys
try:
    connection = http.client.HTTPConnection("127.0.0.1",int(sys.argv[1]),timeout=1)
    connection.request("GET","/v1/models")
    reply = connection.getresponse()
    if reply.status != 200 or not any(m["id"]=="coder390" for m in json.load(reply)["data"]): sys.exit(1)
except (OSError,ValueError,KeyError,TypeError,http.client.HTTPException):
    sys.exit(1)
READY
        then break 2; fi
        sleep 0.2
    done
    close_forward
    sleep "$attempt"
done
[[ -n $pid ]] || { echo 'BW endpoint unavailable before trial' >&2; exit 1; }
run_case(){
    local name=$1
    shift
    local log="$out/$name.log"
    RUN=$(mktemp -d "$out/$name.XXXXXX")
    export RUN
    echo "$RUN" >"$log"
    kill -0 "$pid"
    xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
        export DESKTOP_PILOT_XVFB="$DISPLAY" SAL_USE_VCLPLUGIN=gen
        exec target/ff-env/bin/python -u "${runner:-tests/office/run.py}" "$@"
    ' sh "$@" >>"$log" 2>&1 || echo "$name unsuccessful"
    tail -1 "$log"
    test -s "$RUN/result.json"
}
if [[ ${1:-} == --late-edit ]]; then
    export runner=tests/web/late_edit.py MATCH_MOVE=1
    run_case late-edit "$port"
    target/ff-env/bin/python - "$RUN/result.json" <<'CHECK'
import json,sys
r=json.load(open(sys.argv[1]))
assert r["verified"] and r["status"]=="done"
assert len(r["steps"])==2 and r["steps"][1]["restore"]
assert [value for _,value in r["samples"]]==[False,True,False,True]
CHECK
    exit 0
fi
if [[ ${1:-} == --miniwob ]]; then
    export runner=tests/web/minibench.py MATCH_MOVE=1
    mini=target/miniwob-upstream
    pinned=b128d8472480aa7df5152d87d3b4f0d5995eaa7d
    if [[ ! -d $mini ]]; then
        git init "$mini"
        git -C "$mini" fetch --depth=1 https://github.com/Farama-Foundation/miniwob-plusplus.git "$pinned"
        git -C "$mini" checkout --detach "$pinned"
    fi
    [[ $(git -C "$mini" rev-parse HEAD) == "$pinned" ]]
    git -C "$mini" diff --quiet HEAD -- miniwob/html
    sha256sum scripts/{web_agent,web_stream,web_recovery}.py tests/web/{chrome,sites,minibench}.py tests/office/freefall_trial.py "$PILOT" >"$out/frozen.sha256"
    seeds=(137 821)
    if [[ ${MINI_FRESH:-0} == 1 ]];then seeds=(2467 9151);fi
    if [[ -n ${MINI_SEEDS:-} ]];then
        read -r -a seeds <<< "$MINI_SEEDS"
        [[ ${#seeds[@]} == 2 && ${seeds[0]} != "${seeds[1]}" && $MINI_SEEDS =~ ^[0-9]+\ [0-9]+$ ]] || exit 2
    fi
    for task in click-button click-link click-button-sequence enter-text click-checkboxes search-engine; do
        jobs=()
        for seed in "${seeds[@]}";do
            order=(dp ff)
            if [[ $seed == "${seeds[1]}" ]];then order=(ff dp); fi
            for engine in "${order[@]}";do
                run_case "$task-$seed-$engine" "$task" "$seed" "$engine" "$port" &
                jobs+=("$!")
                sleep 0.4
            done
        done
        for job in "${jobs[@]}"; do wait "$job"; done
    done
    sha256sum --check "$out/frozen.sha256"
    target/ff-env/bin/python tests/web/minibench.py "$out"
    exit 0
fi
if [[ ${1:-} == --sites || ${1:-} == --holdout || ${1:-} == --field ]]; then
    export runner=tests/web/sites.py MATCH_MOVE=1
    sha256sum tests/flows/score.py tests/web/{chrome,sites,field,timing,score_sites}.py scripts/{web_agent,web_stream,web_recovery,desktop_agent}.py tests/office/{freefall_trial.py,match.sh} "$PILOT" > "$out/frozen.sha256"
    jobs=()
    i=0
    tasks=(calc length wiki date temp map python theme)
    batch=${MATCH_BATCH:-2}
    [[ $batch =~ ^[124]$ ]] || exit 2
    if [[ $1 == --holdout ]]; then tasks=(soup miles wolf geo); fi
    if [[ $1 == --field ]]; then tasks=(epoch giga words todo search iana percent time); fi
    for task in "${tasks[@]}"; do
        ((++i))
        if ((i%2)); then order=(dp ff); else order=(ff dp); fi
        if [[ ${REVERSE_ORDER:-0} == 1 ]]; then order=("${order[1]}" "${order[0]}"); fi
        for engine in "${order[@]}"; do
            run_case "$task-$engine" "$task" "$engine" "$port" &
            jobs+=("$!")
            sleep 0.4
        done
        if ((i%batch==0));then
            for job in "${jobs[@]}"; do wait "$job"; done
            jobs=()
        fi
    done
    sha256sum --check "$out/frozen.sha256"
    target/ff-env/bin/python tests/web/score_sites.py "$out" "$1" >"$out/results.csv"
    python3 tests/flows/score.py --web "$out/results.csv" | tee "$out/tiers.txt"
    exit 0
fi
if [[ ${1:-} == --selenium ]]; then
    export runner=tests/web/run.py MATCH_MOVE=1
    for engine in dp ff; do
        run_case "selenium-0-$engine" selenium 0 "$engine" "$port"
    done
    target/ff-env/bin/python tests/web/score.py "$out" >"$out/results.csv"
    exit 0
fi
if [[ ${1:-} == --web ]]; then
    export runner=tests/web/run.py MATCH_MOVE=1
    shift
    if (( $# == 0 )); then set -- 17 64; fi
    i=0
    for seed in "$@"; do
        for task in shop form book; do
            ((++i))
            if ((i%2)); then order=(dp ff); else order=(ff dp); fi
            for engine in "${order[@]}"; do
                run_case "$task-$seed-$engine" "$task" "$seed" "$engine" "$port"
            done
        done
    done
    target/ff-env/bin/python tests/web/score.py "$out" >"$out/results.csv"
    exit 0
fi
if [[ ${1:-} == --retry-move ]]; then
    export MATCH_MOVE=1 MATCH_OFFICE=basic
    run_case basic-19-ff --seed 19 --reverse --freefall "$port"
    exit 0
fi
if [[ ${1:-} == --repeat-save ]]; then
    export MATCH_OFFICE=guided MATCH_MOVE=1 MATCH_SAVE=1
    for pair in 1:42 2:95 3:42 4:95; do
        round=${pair%:*}
        seed=${pair#*:}
        if ((round<=2)); then order=(ff dp); else order=(dp ff); fi
        for engine in "${order[@]}"; do
            args=(--stream-actions)
            if [[ $engine == ff ]]; then args=(--freefall "$port"); fi
            run_case "repeat$round-$seed-$engine" --seed "$seed" --fast-office "${args[@]}"
        done
    done
    target/ff-env/bin/python tests/office/score_match.py "$out"
    exit 0
fi
stream=0
if [[ ${1:-} == --stream-actions ]]; then
    stream=1
    export MATCH_MOVE=1
elif [[ $# != 0 ]];then
    echo "usage: $0 [--stream-actions|--retry-move|--repeat-save|--web [seeds...]|--miniwob|--sites|--field|--holdout|--selenium]" >&2
    exit 2
fi
i=0
for spec in basic:87 basic:19:r guided:42 guided:53:r guided:95 guided:27:r;do
    IFS=: read -r mode seed reverse <<<"$spec"
    export MATCH_OFFICE=$mode
    opts=(--seed "$seed")
    if [[ $reverse == r ]];then opts+=(--reverse);fi
    ((++i))
    if ((i%2));then order=(ff dp);else order=(dp ff);fi
    if ((i==3 || i==4));then order=("${order[1]}" "${order[0]}");fi
    for engine in "${order[@]}";do
        args=()
        if [[ $engine == ff ]];then args=(--freefall "$port");fi
        if ((stream));then
            args+=(--fast-office)
            if [[ $engine == dp ]];then args+=(--stream-actions);fi
        fi
        run_case "$mode-$seed-$engine" "${opts[@]}" "${args[@]}"
    done
done
target/ff-env/bin/python tests/office/score_match.py "$out"
