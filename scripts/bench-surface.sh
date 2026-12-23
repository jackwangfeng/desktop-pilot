#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
unset PILOT_WEB_DIR
cargo build --locked --release -p pilot-core --lib
swiftc -swift-version 5 -target "$(uname -m)-apple-macosx14.2" -O -import-objc-header live-core/include/pilot.h macos/{Core,HardwareVideo}.swift scripts/bench-surface.swift target/release/libpilot_core.a -o target/bench-surface
target/bench-surface
