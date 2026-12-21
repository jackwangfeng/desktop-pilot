#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export ORDER_SEED="${ORDER_SEED:-$(date +%s)}"
echo "Order seed $ORDER_SEED"
exec tests/calc/ab.sh --visual --save-wait-ms 2000 "$@"
