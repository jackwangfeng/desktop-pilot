#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked -p pilot-core -p pilot-web -p pilot-agent --lib --bin pilot-cli --bin pilot-agent
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" dbus-run-session -- /usr/bin/python3 pilot-agent/tests/text_compare.py "$@"
