#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
model=${1:-mini}
case "$model" in mini|venus) ;; *) exit 2 ;; esac
cargo build --release --locked -p pilot-core -p pilot-web -p pilot-agent --lib --bin pilot-cli --bin pilot-agent
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" dbus-run-session -- /usr/bin/python3 pilot-agent/tests/omni_action.py "$model" "${@:2}"
