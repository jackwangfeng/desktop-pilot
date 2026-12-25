#!/usr/bin/env bash
# Linux -> Windows x64. Supply matched release engine artifacts in target/enginewin
# and install the x86_64-pc-windows-gnu and wasm32-unknown-unknown Rust targets.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
if [[ -z ${PILOT_WEB_DIR:-} ]]; then
    bash scripts/build-viewer.sh web
    export PILOT_WEB_DIR="$root/viewer/build/web"
fi
# OpenH264 needs the MinGW C++ runtime. Prefer static archives so the
# portable bundle also starts on machines without a development toolchain.
cxx=${CXX_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-g++}
support="$root/target/mingw-static"
mkdir -p "$support"
for lib in libstdc++.a libwinpthread.a; do
    path=$("$cxx" -print-file-name="$lib")
    if [[ ! -f $path ]]; then
        path=$(x86_64-w64-mingw32-gcc -print-file-name="$lib")
    fi
    [[ -f $path ]] || { echo "Install MinGW-w64 g++ and $lib" >&2; exit 1; }
    ln -sfn "$(realpath "$path")" "$support/$lib"
done
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS:-} -Lnative=$support"
cargo build --locked --release --target x86_64-pc-windows-gnu -p pilot-windows -p pilot-web --lib
cargo build --locked --release --target x86_64-pc-windows-gnu -p pilot-web -p pilot-agent -p pilot-windows --bins
engine="$root/target/enginewin"
rust="$root/target/x86_64-pc-windows-gnu/release"
sdk=$(dirname "$(dirname "$(readlink -f "$(command -v flutter)")")")
icu="$sdk/bin/cache/artifacts/engine/linux-x64/icudtl.dat"
out="$root/target/windows-bundle"
for f in "$icu" "$engine"/{flutter_windows.h,flutter_windows.dll,flutter_windows.dll.lib,gen_snapshot.exe} "$rust"/{pilot_windows.dll,pilot_web.dll}; do
    if [[ ! -s $f ]]; then echo "Missing Windows build input $f" >&2; exit 1; fi
done

# Isolate the Flutter build hash and generated files from other platform builds.
tmp=$(mktemp -d "$root/target/windows-build.XXXXXX")
trap 'rm -r -- "$tmp"' EXIT
mkdir -p "$tmp/src" "$tmp/bundle/data"
cp -r viewer/{assets,lib,pubspec.yaml,pubspec.lock} "$tmp/src/"
(
    cd "$tmp/src"
    flutter pub get --offline
    flutter assemble -dTargetPlatform=windows-x64 -dBuildMode=release \
        -dTargetFile=lib/main.dart --output=build/win kernel_snapshot_program
    cp .dart_tool/flutter_build/*/app.dill ../app.dill
    flutter build bundle --target-platform windows-x64 --release --no-pub \
        --asset-dir=../bundle/data/flutter_assets
)

# Use the real Windows AOT compiler rather than a Linux libapp.so.
export WINEPREFIX="$root/target/pilot-build-wine" WINEDEBUG=-all
(
    cd "$tmp"
    xvfb-run -a -s "-screen 0 1280x900x24 -nolisten tcp" wine "$engine/gen_snapshot.exe" \
        --deterministic --snapshot_kind=app-aot-elf --elf=bundle/data/app.so --strip app.dill
)
test -s "$tmp/bundle/data/app.so"
cp "$icu" "$tmp/bundle/data/icudtl.dat"
mkdir -p "$tmp/bundle/service"
cp "$rust/pilot-service.exe" scripts/windows-service.ps1 scripts/service-manager.ps1 docs/windows-service.md "$tmp/bundle/service/"
cp web-live/wasm/licenses/OpenH264.txt "$tmp/bundle/"
cp "$rust"/{pilot_windows.dll,pilot_web.dll,pilot-cli.exe,pilot-mcp.exe,pilot-agent.exe,pilot-resident.exe} "$engine/flutter_windows.dll" "$tmp/bundle/"
version=$(sed -n 's/^version: //p' viewer/pubspec.yaml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+\+[0-9]+$ ]]
x86_64-w64-mingw32-windres -c 65001 -O coff \
    -D "PILOT_VERSION=${version//[.+]/,}" -D "PILOT_FILE=${version/+/.}" \
    -D "PILOT_PRODUCT=${version%+*}" windows-agent/version.rc "$tmp/version.o"
x86_64-w64-mingw32-gcc -std=c11 -Wall -O2 -s -mwindows -municode \
    -I"$engine" windows-agent/runner.c "$tmp/version.o" "$engine/flutter_windows.dll.lib" \
    -ld3d11 -ldxguid -lshell32 -lole32 -lgdi32 -limm32 -lcomctl32 -lwtsapi32 -o "$tmp/bundle/DesktopPilot.exe"
# Replace just the prior generated bundle, after all build steps succeeded.
if [[ -e $out ]]; then mv "$out" "$tmp/previous"; fi
mv "$tmp/bundle" "$out"
echo "$out"
