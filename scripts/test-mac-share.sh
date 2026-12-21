#!/bin/bash
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cat viewer/macos/Runner/MinimizingWindow.swift scripts/test-mac-share.swift >"$tmp/check.swift"
swift "$tmp/check.swift" "${1:-viewer/build/macos/Build/Products/Release/DesktopPilot.app/Contents/Frameworks/libpilot_host.dylib}"
