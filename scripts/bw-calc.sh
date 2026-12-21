#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
exec tests/calc/ab.sh --bw --save-wait-ms 2000 "$@"
