#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/target"
(cd viewer && flutter pub get --offline) || (cd viewer && flutter pub get)
case ${1:-web} in
dmg)
    bash scripts/build-viewer.sh macos
    bash scripts/package-macos.sh
    ;;
web)
    cargo build --locked -p pilot-web --lib --release --target wasm32-unknown-unknown
    cargo build --locked -p pilot-gateway --release
    (cd viewer && flutter build web --no-pub --no-web-resources-cdn --pwa-strategy=none)
    cp target/wasm32-unknown-unknown/release/pilot_web.wasm web-live/decoder.js viewer/build/web/
    ;;
linux)
    cargo build --locked -p pilot-web --lib --release
    (cd viewer && flutter build linux --no-pub --release)
    cp target/release/libpilot_web.so viewer/build/linux/*/release/bundle/lib/
    ;;
macos)
    if [[ -z ${PILOT_WEB_DIR:-} ]]; then
        bash scripts/build-viewer.sh web
        export PILOT_WEB_DIR="$PWD/viewer/build/web"
    fi
    export MACOSX_DEPLOYMENT_TARGET=14.2
    cargo build --locked -p pilot-web --lib --release
    cargo build --locked -p pilot-web -p pilot-agent --bins --release
    cargo build --locked -p pilot-core --lib --release
    swiftc -swift-version 5 -target "$(uname -m)-apple-macosx14.2" -O -D EMBEDDED -emit-library -Xlinker -u -Xlinker _dp_file -Xlinker -u -Xlinker _dp_settings -Xlinker -u -Xlinker _dp_update \
      -import-objc-header live-core/include/pilot.h macos/{AXTarget,ChatWindows,DesktopTarget,Core,Delta,Demo,HardwareVideo,Host,Local,Session,Socket,ViewerCredentials,Windows}.swift target/release/libpilot_core.a \
      -o target/release/libpilot_host.dylib
    (cd viewer && flutter build macos --no-pub --release)
    app="viewer/build/macos/Build/Products/Release/DesktopPilot.app"
    cp target/release/{pilot-cli,pilot-mcp,pilot-agent,pilot-resident} "$app/Contents/MacOS/"
    # Keep a consistent signing identity across upgrades for macOS privacy permissions.
    identity=${PILOT_MAC_SIGN_IDENTITY:--}
    if [[ "$identity" == - ]]; then
        echo "Warning: ad-hoc signing. Updating may require renewed Screen Recording and Accessibility consent." >&2
    else
        for framework in "$app"/Contents/Frameworks/*.framework; do
            codesign -f -s "$identity" "$framework"
        done
    fi
    for tool in pilot-cli pilot-mcp pilot-agent pilot-resident; do codesign -f -s "$identity" "$app/Contents/MacOS/$tool"; done
    cp target/release/libpilot_host.dylib "$app/Contents/Frameworks/"
    codesign -f -s "$identity" "$app/Contents/Frameworks/libpilot_host.dylib"
    cp target/release/libpilot_web.dylib "$app/Contents/Frameworks/"
    codesign -f -s "$identity" "$app/Contents/Frameworks/libpilot_web.dylib"
    codesign -f -s "$identity" "$app"
    codesign --verify --deep --strict "$app"
    if [[ -n ${PILOT_MAC_UPGRADE_FROM:-} ]]; then
        bash scripts/check-mac-upgrade.sh "$PILOT_MAC_UPGRADE_FROM" "$app"
    fi
    ;;
*) echo 'usage: scripts/build-viewer.sh web|linux|macos|dmg' >&2;exit 2;;
esac
