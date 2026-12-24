#!/bin/bash
# Run after the general benchmark, without any other inference on BW.
set -euo pipefail
cd "$(dirname "$0")/../.."
tests/office/match.sh --prepare
cargo build --locked --release -p pilot-agent -p pilot-core -p pilot-web --lib --bin pilot-agent --bin pilot-cli
export PILOT="$PWD/target/release/desktop-pilot" PYTHONDONTWRITEBYTECODE=1 LC_ALL=C.UTF-8 MATCH_MOVE=1 RECORD=1
export PYTHONPATH="$PWD/scripts:$PWD/src:$PWD/tests/office:$PWD/target/freefall-upstream/src"
out=$(mktemp -d "$PWD/target/skill-match.XXXXXX")
echo "$out"
for attempt in 1 2 3; do
    source scripts/bw-tunnel.sh
    trap 'kill "$tunnel" 2>/dev/null || true' EXIT
    for _ in {1..30}; do
        kill -0 "$tunnel" 2>/dev/null || break
        if curl -q -fs --noproxy '*' --max-time 2 "http://127.0.0.1:$port/v1/models" | grep -q 'coder390'; then
            break 2
        fi
        sleep 0.25
    done
    kill "$tunnel" 2>/dev/null || true
    wait "$tunnel" 2>/dev/null || true
    trap - EXIT
    if ((attempt==3));then echo 'BW unavailable before trial' >&2; exit 1;fi
done
sha256sum tests/web/{skill_match.py,skill_match.sh,score_skills.py,chrome.py,sites.py,timing.py,field.py} tests/office/freefall_trial.py target/release/{desktop-pilot,pilot-agent,pilot-cli,libpilot_core.so} >"$out/frozen.sha256"
run_case(){
    export RUN="$out/$1-$2"
    mkdir "$RUN"
    xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
        export DESKTOP_PILOT_XVFB="$DISPLAY"
        exec target/ff-env/bin/python -u tests/web/skill_match.py "$@"
    ' sh "$1" "$2" "$port" >"$RUN.log" 2>&1
    tail -1 "$RUN.log"
    test -s "$RUN/result.json"
}
tasks=(epoch words search iana python wolf miles)
# Page loads overlap, controllers share the same serial lock as in sites.py.
for phase in learn paired; do
    jobs=()
    for i in "${!tasks[@]}";do
        modes=(learn)
        if [[ $phase == paired ]];then
            modes=(replay ff)
            if ((i%2));then modes=(ff replay);fi
        fi
        for mode in "${modes[@]}";do
            kill -0 "$tunnel"
            run_case "${tasks[i]}" "$mode" &
            jobs+=("$!")
            sleep 0.4
        done
        if (( ${#jobs[@]} >= 4 || i+1 == ${#tasks[@]} ));then
            for job in "${jobs[@]}";do wait "$job";done
            jobs=()
        fi
    done
done
sha256sum --check "$out/frozen.sha256"
target/ff-env/bin/python tests/web/score_skills.py "$out"
