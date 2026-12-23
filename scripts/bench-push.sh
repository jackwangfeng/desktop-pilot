#!/usr/bin/env bash
# macOS, no screen recording or accessibility permission required.
set -euo pipefail
cd "$(dirname "$0")/.."
unset PILOT_WEB_DIR
dir=$(mktemp -d)
export PILOT_FIXTURE="$dir/endpoint"
trap 'rm -rf "$dir"' EXIT
cargo build --release --locked --lib -p pilot-web
export PILOT_LIB="$PWD/target/release/libpilot_web.dylib"
cargo test --release --locked -p pilot-core --lib synthetic_push_source --no-run
cargo test --release --locked -p pilot-core --lib synthetic_push_source -- --ignored &
pid=$!
for i in {1..100}; do [[ -s "$PILOT_FIXTURE" ]] && break; sleep .1; done
test -s "$PILOT_FIXTURE"
cd viewer
flutter pub get --offline
for push in 0 1 1 0; do
  PILOT_PUSH=$push flutter test --no-pub -r expanded test/push_loopback_test.dart
done
rm "$PILOT_FIXTURE"
wait "$pid"
