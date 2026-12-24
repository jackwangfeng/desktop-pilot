#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cp scripts/test-mac-display.swift "$tmp/main.swift"
swiftc -swift-version 5 -target "$(uname -m)-apple-macosx14.2" -D EMBEDDED \
  -import-objc-header live-core/include/pilot.h \
  macos/{AXTarget,ChatWindows,DesktopTarget,Core,Delta,Demo,HardwareVideo,Host,Local,Session,Socket,ViewerCredentials,Windows}.swift \
  "$tmp/main.swift" target/release/libpilot_core.a -o "$tmp/test-display"
"$tmp/test-display"
