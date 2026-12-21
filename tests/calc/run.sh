#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
cargo build --release --locked
uv venv --allow-existing target/sdk
uv pip install --python target/sdk/bin/python mcp==1.30.0 openpyxl==3.1.5
export ROOT="$PWD"
export RUN="$(mktemp -d "$PWD/target/calc.XXXXXX")"
echo "$RUN"
cd "$RUN"
"$ROOT/target/sdk/bin/python" "$ROOT/tests/calc/orders.py"
export LC_ALL=C.UTF-8
SAL_USE_VCLPLUGIN=svp libreoffice "-env:UserInstallation=file://$RUN/convert" --headless --convert-to ods Order.xlsx
xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -ec '
    export DESKTOP_PILOT_XVFB="$DISPLAY" SAL_USE_VCLPLUGIN=gen
    libreoffice "-env:UserInstallation=file://$RUN/profile" --nologo --norestore --nofirststartwizard Order.ods >&2 &
    office=$!
    trap "kill $office 2>/dev/null || true" EXIT
    id=$(timeout 15 xdotool search --sync --onlyvisible --class libreoffice-calc | head -1)
    test -n "$id"
    sleep 1
    xprop -id "$id" WM_NAME | grep -F Order.ods
    xprop -id "$id" -f _NET_WM_NAME 8u -set _NET_WM_NAME "DesktopPilot Order.ods"
    "$ROOT/target/sdk/bin/python" "$ROOT/tests/calc/client.py" "$id"
'
