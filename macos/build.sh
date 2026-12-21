#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=14.2
root="$(cd .. && pwd)"
export CARGO_TARGET_DIR="$root/target"
cargo build --manifest-path "$root/Cargo.toml" -p pilot-core --release --locked
out="$PWD/build/DesktopPilot Rust.app"
mkdir -p "$out/Contents/MacOS"
cat > "$out/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.desktoppilot.rust</string>
<key>CFBundleName</key><string>DesktopPilot Rust</string>
<key>CFBundleExecutable</key><string>DesktopPilot</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.7.4</string>
<key>CFBundleVersion</key><string>12</string>
<key>LSMinimumSystemVersion</key><string>14.2</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSScreenCaptureUsageDescription</key><string>Share the selected window with DesktopPilot.</string>
</dict></plist>
PLIST
swiftc -swift-version 5 -target "$(uname -m)-apple-macosx14.2" -O \
  -import-objc-header "$root/live-core/include/pilot.h" ./*.swift \
  "$CARGO_TARGET_DIR/release/libpilot_core.a" -o "$out/Contents/MacOS/DesktopPilot"
codesign --force -s - "$out"
codesign --verify --strict "$out"
