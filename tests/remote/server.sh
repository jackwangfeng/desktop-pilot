#!/bin/bash
set -eu
if [[ $1 == controls || $1 == live ]]; then
    python3 tests/remote/gtk_panel.py &
    ui=$!
    wid=$(timeout 8 xdotool search --sync --onlyvisible --pid "$ui" --name '^Remote GTK console$' | head -1)
    sleep .5
    if [[ $1 == live ]];then
        trap 'kill "$ui" 2>/dev/null || true' EXIT
        python3 scripts/remote_controls.py "$wid" "Remote GTK console" --allow-actions --live --socket "$RUN/controls.sock"
        exit
    fi
    python3 scripts/remote_controls.py "$wid" 'Remote GTK console' --allow-actions --socket "$RUN/controls.sock" &
    agent=$!
else
    python3 tests/remote/panel.py &
    ui=$!
fi
trap 'kill "$ui" ${agent:-} 2>/dev/null || true' EXIT
x11vnc -display "$DISPLAY" -rfbport 0 -rfbportv6 0 -noipv6 -no6 -unixsock "$RUN/vnc.sock" -nopw -once -noxdamage -noshm -nosel -desktop DesktopPilotRemote
