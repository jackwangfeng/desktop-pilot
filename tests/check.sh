#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case " $* " in
  *" --wine "*)
    cargo build --release --locked --target x86_64-pc-windows-gnu
    WINEPREFIX="$(mktemp -d)"
    export WINEPREFIX WINEDEBUG=-all
    trap 'wineserver -k || true; rm -rf "$WINEPREFIX"' EXIT
    ;;
  *) cargo build --release --locked ;;
esac
xvfb-run -a -s "-screen 0 1024x768x24 -nolisten tcp -noreset" sh -c '
  export DESKTOP_PILOT_XVFB="$DISPLAY"
  if [ -n "${WINEPREFIX:-}" ] && [ "${1:-}" = "--wine" ]; then
    wineboot -u
    wineserver -p60
  fi
  python3 tests/desktop.py "$@"
' sh "$@"
