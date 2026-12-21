#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
uv venv --allow-existing target/sdk
uv pip install --python target/sdk/bin/python pillow==13.0.0
export PYTHONPATH="$PWD/scripts" PYTHONDONTWRITEBYTECODE=1
export RUN="$(mktemp -d "$PWD/target/temporal.XXXXXX")"
echo "$RUN"
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    exec target/sdk/bin/python -u tests/office/temporal.py
'
