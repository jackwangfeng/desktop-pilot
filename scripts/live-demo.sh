#!/bin/bash
# Interactive viewer on the local display, GTK target on an independent Xvfb.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target
cargo build --locked --release -p pilot-core
RUN=$(mktemp -d "$PWD/target/interactive.XXXXXX")
export RUN PYTHONDONTWRITEBYTECODE=1
echo "$RUN"
setsid xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" dbus-run-session -- bash tests/remote/server.sh live >"$RUN/server.log" 2>&1 &
server=$!
cleanup(){
    kill -TERM -- "-$server" 2>/dev/null || true
    if [[ -n ${tunnel:-} ]];then kill "$tunnel" 2>/dev/null || true;fi
}
trap cleanup EXIT
if [[ ${1:-} == --bw ]];then
    source scripts/bw-tunnel.sh
    shift
    set -- --port "$port" "$@"
fi
for i in {1..100};do
    if [[ -S $RUN/controls.sock ]];then break;fi
    sleep .1
done
test -S "$RUN/controls.sock"
/usr/bin/python3 scripts/pilot_live.py "$RUN/controls.sock" --goal "Replace the Ticket number field with the six-digit ticket shown above it, then click Verify once. Return done when Verified is shown." "$@"
