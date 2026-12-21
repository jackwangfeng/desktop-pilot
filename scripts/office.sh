#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ -x ./desktop-pilot ]; then
    PILOT="$PWD/desktop-pilot"
else
    cargo build --release --locked
    PILOT="${CARGO_TARGET_DIR:-$PWD/target}/release/desktop-pilot"
fi
export PILOT
previous=''
for arg in "$@"; do
    case "$arg" in
        --direct|--direct-still|--joy-stream) ./scripts/vision/connect.sh joyact ;;
        --observer=joy|--observer=mini) ./scripts/vision/connect.sh "${arg#*=}" ;;
        joy|mini) if [ "$previous" = "--observer" ]; then ./scripts/vision/connect.sh "$arg"; fi ;;
    esac
    previous=$arg
done
uv venv --allow-existing target/sdk
uv pip install --python target/sdk/bin/python mcp==1.30.0 openpyxl==3.1.5 pillow==13.0.0
export PYTHONPATH="$PWD/scripts" PYTHONDONTWRITEBYTECODE=1 LC_ALL=C.UTF-8
export RUN="$(mktemp -d "$PWD/target/office.XXXXXX")"
echo "$RUN"
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY" SAL_USE_VCLPLUGIN=gen
    exec target/sdk/bin/python -u tests/office/run.py "$@"
' sh "$@"
