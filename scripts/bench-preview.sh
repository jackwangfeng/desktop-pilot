#!/usr/bin/env bash
# On macOS or Windows (Git Bash), redirect stdout to a CSV file.
set -euo pipefail
cd "$(dirname "$0")/.."
unset PILOT_WEB_DIR
echo 'tag,round,case,protocol,stage,json_bytes,encode_json_us,decode_rgba_us'
cargo test --release --locked -p pilot-core --lib repair_tests::preview_bench -- --ignored --nocapture |
    awk '/PILOT,/ {sub(/^.*PILOT,/,"PILOT,"); print; n++; next} {print > "/dev/stderr"} END {if(n!=84) exit 1}'
