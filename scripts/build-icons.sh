#!/usr/bin/env bash
# Render the brand master for the Flutter UI and native launchers.
# Requires gdk-pixbuf-thumbnailer with SVG support and ImageMagick.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
master=assets/brand/DesktopPilot.svg
render() { gdk-pixbuf-thumbnailer -s "$2" "$1" "$3"; }
# Leave room around the macOS icon in the Dock.
sed 's/viewBox="0 0 128 128"/viewBox="-12 -12 152 152"/' "$master" >"$tmp/mac.svg"
for n in 16 32 64 128 256 512 1024; do
  render "$tmp/mac.svg" "$n" "viewer/macos/Runner/Assets.xcassets/AppIcon.appiconset/app_icon_$n.png"
done
icons=()
for n in 16 20 24 32 40 48 64 128 256; do
  render "$master" "$n" "$tmp/$n.png"
  icons+=("$tmp/$n.png")
done
convert "${icons[@]}" viewer/windows/runner/resources/app_icon.ico
cp "$tmp/256.png" viewer/assets/DesktopPilot.png
cp "$tmp/32.png" viewer/web/favicon.png
# Maskable icons need full bleed and a safe margin for circular crops.
sed 's/viewBox="0 0 128 128"/viewBox="-12 -12 152 152"/;s/<rect .*\/>/<rect x="-12" y="-12" width="152" height="152" fill="url(#sky)"\/>/' "$master" >"$tmp/mask.svg"
for n in 192 512; do
  render "$master" "$n" "viewer/web/icons/Icon-$n.png"
  render "$tmp/mask.svg" "$n" "viewer/web/icons/Icon-maskable-$n.png"
done
