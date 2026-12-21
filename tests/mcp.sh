#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
uv venv --allow-existing target/sdk
uv pip install --python target/sdk/bin/python mcp==1.30.0 pillow==13.0.0
if [ "${1:-}" = "--wine" ]; then
    cargo build --release --locked --target x86_64-pc-windows-gnu
    WINEPREFIX="$(mktemp -d)"
    export WINEPREFIX WINEDEBUG=-all
    trap 'wineserver -k || true; rm -rf "$WINEPREFIX"' EXIT
    xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
        export DESKTOP_PILOT_XVFB="$DISPLAY"
        wine target/x86_64-pc-windows-gnu/release/desktop-pilot.exe --dry-run < examples/demo.json >/dev/null
        target/sdk/bin/python tests/vision.py --wine
    '
else
    cargo build --release --locked
    timeout 15 target/sdk/bin/python tests/cancel.py
    target/sdk/bin/python tests/vision.py
fi
