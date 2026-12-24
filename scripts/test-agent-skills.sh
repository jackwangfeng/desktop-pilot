#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in ""|--bw) ;; *) echo "usage: $0 [--bw]" >&2; exit 2;; esac
cargo build --release --locked -p pilot-core -p pilot-web -p pilot-agent --lib --bin pilot-cli --bin pilot-agent
args=()
if [[ ${1:-} == --bw ]]; then
    source scripts/bw-tunnel.sh
    trap 'kill "$tunnel" 2>/dev/null || true' EXIT
    args=(--port "$port")
fi
for app in gtk chrome; do
    interpreter=/usr/bin/python3
    if [[ $app == chrome ]]; then interpreter=python3; fi
    echo "Testing $app"
    PYTHONPATH=tests/web:scripts xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
        dbus-run-session -- "$interpreter" "pilot-agent/tests/learn_$app.py" "${args[@]}"
done
echo "Testing catalog"
PYTHONPATH=tests/web:scripts xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
    dbus-run-session -- python3 pilot-agent/tests/learn_chrome.py --catalog "${args[@]}"
echo "Testing visual"
PYTHONPATH=tests/web:scripts xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" \
    dbus-run-session -- python3 pilot-agent/tests/learn_visual.py "${args[@]}"
