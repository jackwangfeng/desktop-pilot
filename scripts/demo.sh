#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -x ./desktop-pilot ]; then
    binary=./desktop-pilot
else
    cargo build --release --locked
    binary=target/release/desktop-pilot
fi
xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp" sh -c '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    exec "$1" --demo
' sh "$binary"
