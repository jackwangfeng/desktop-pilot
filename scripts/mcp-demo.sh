#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
bin=./target/release/desktop-pilot
if [ -x ./desktop-pilot ]; then bin=./desktop-pilot; fi
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -c '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    bin=$1
    shift
    exec "$bin" --mcp-demo "$@"
' sh "$bin" "$@"
