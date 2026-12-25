#!/bin/bash
# Build fixture-only adapters from local checkouts, leaving installed applications alone.
set -euo pipefail
if [[ $# -ne 3 || "$(uname)" != Darwin ]]; then
    echo 'Usage on macOS: build_mac_three.sh FREEFALL_REPO MINI_REPO NEW_DIRECTORY' >&2
    exit 2
fi
umask 077
src=$(cd "$(dirname "$0")" && pwd)
ff=3e3ff81aa4eb66c88b6e5cfe7e66a194e7bd8209
mini=dcd095abbcc23d3f35b64e15087e6e940232bda9
mkdir "$3"
git -C "$1" archive "$ff" app/Package.swift app/Sources app/Resources app/Tests | tar -C "$3" -xf -
for f in Core/MiniSkydiveTypes Input/QuartzActionExecutor; do
    git -C "$2" show "$mini:app/Sources/MiniSkydiveKit/$f.swift" > "$3/${f##*/}.swift"
done
cd "$3"
mv app/Sources/freefall-client upstream-cli
mkdir app/Sources/freefall-client
cp "$src/FreefallBench.swift" app/Sources/freefall-client/main.swift
cp "$src"/{mac_three,mac_pool,mac_pool_guards,mac_pool_unconfirmed,mac_routines,mac_mini,mac_skills,score_mac_three,report_mac_pool}.py .
cp "$src"/{Fixture,front,MiniBench}.swift .
# Keep the directory name expected by the two independent app-path checks.
contents=mini71742/FixtureApp.app/Contents
mkdir -p "$contents/MacOS"
cp app/Resources/FixtureApp-Info.plist "$contents/Info.plist"
swiftc -O Fixture.swift -o "$contents/MacOS/FixtureApp"
codesign --sign - mini71742/FixtureApp.app
swiftc -O front.swift -o front
swiftc -O -parse-as-library MiniBench.swift MiniSkydiveTypes.swift QuartzActionExecutor.swift -o mini71742/run
(cd app && swift build -c release --product freefall-client)
