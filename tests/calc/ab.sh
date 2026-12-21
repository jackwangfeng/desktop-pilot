#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
if [ -x ./desktop-pilot ]; then
    PILOT="$PWD/desktop-pilot"
else
    cargo build --release --locked
    PILOT="${CARGO_TARGET_DIR:-$PWD/target}/release/desktop-pilot"
fi
export PILOT
uv venv --allow-existing target/sdk
uv pip install --python target/sdk/bin/python mcp==1.30.0 openpyxl==3.1.5 pillow==13.0.0
export ROOT="$PWD" PYTHONPATH="$PWD/scripts" PYTHONDONTWRITEBYTECODE=1
export RUN="$(mktemp -d "$ROOT/target/ab.XXXXXX")"
echo "$RUN"
cd "$RUN"
export LC_ALL=C.UTF-8
"$ROOT/target/sdk/bin/python" "$ROOT/tests/calc/orders.py" "$@"
SAL_USE_VCLPLUGIN=svp libreoffice "-env:UserInstallation=file://$RUN/convert" --headless --convert-to ods Order.xlsx
export SAL_USE_VCLPLUGIN=gen
exec xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY"
    exec "$ROOT/target/sdk/bin/python" -u "$ROOT/tests/calc/ab.py" "$@"
' sh "$@"
