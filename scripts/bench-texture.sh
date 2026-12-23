#!/bin/bash
# Time frame preparation only. The benchmark has its own application ID,
# no connection manager, and never starts desktop sharing.
set -euo pipefail
cd "$(dirname "$0")/../viewer"
d=$(mktemp -d "${TMPDIR:-/tmp}/pilot-texture.XXXXXXXX")
trap 'rm -rf "$d"' EXIT
tar --exclude=ephemeral --exclude=Pods --exclude=Flutter-Generated.xcconfig --exclude=flutter_export_environment.sh -cf - pubspec.yaml pubspec.lock lib macos tool assets | tar -xf - -C "$d"
cd "$d"
cp tool/texture_bench.dart lib/main.dart
sed -i '' 's/^PRODUCT_BUNDLE_IDENTIFIER = .*/PRODUCT_BUNDLE_IDENTIFIER = local.desktoppilot.texturebench/' macos/Runner/Configs/AppInfo.xcconfig
flutter pub get --offline
flutter build macos --release --no-pub
app=build/macos/Build/Products/Release/DesktopPilot.app
nm -gU "$app/Contents/MacOS/DesktopPilot" | grep '_pilot_texture_'
open -gn --env "PILOT_BENCH_LOG=$d/results" "$app"
for i in {1..25}; do
    if grep -qE 'PASS|FAIL' results 2>/dev/null; then break; fi
    sleep 1
done
cat results
grep -q PASS results
