#!/bin/bash
# Package a signed release without starting Finder or modifying the installed app.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
app=${1:-"$root/viewer/build/macos/Build/Products/Release/DesktopPilot.app"}
[[ $(uname -s) == Darwin && -d "$app" && $(basename "$app") == DesktopPilot.app ]] || {
    echo "Run on macOS with a built DesktopPilot.app" >&2
    exit 1
}
app=$(cd "$app" && pwd)
codesign --verify --deep --strict "$app"
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
arch=$(lipo -archs "$app/Contents/MacOS/DesktopPilot")
[[ "$arch" == *" "* ]] && arch=universal
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
mkdir -p "$root/target"
tools="$root/scripts/dmg"
work=$(mktemp -d "$root/target/dmg.XXXXXXXX")
mount="$work/mounted"
trap 'if [[ -d "$mount/DesktopPilot.app" ]]; then hdiutil detach "$mount" || exit 1; fi; rm -rf "$work"' EXIT
python3 -m venv "$work/venv"
"$work/venv/bin/python" -m pip install --disable-pip-version-check --only-binary=:all: --require-hashes -r "$tools/requirements.txt"
swift "$tools/background.swift" "$work" "$version"
"$work/venv/bin/dmgbuild" -s "$tools/settings.py" -D "app=$app" -D "background=$work/install.png" "DesktopPilot $version" "$work/install.dmg"
hdiutil verify "$work/install.dmg"
mkdir "$mount"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$work/install.dmg"
[[ $(readlink "$mount/Applications") == /Applications && -f "$mount/.DS_Store" ]]
codesign --verify --deep --strict "$mount/DesktopPilot.app"
cmp "$app/Contents/MacOS/DesktopPilot" "$mount/DesktopPilot.app/Contents/MacOS/DesktopPilot"
hdiutil detach "$mount"
out="$root/target/DesktopPilot-macOS-$arch-$version.dmg"
mv "$work/install.dmg" "$out"
shasum -a 256 "$out"
