#!/bin/bash
# From Linux, against an authorized macOS Freefall Drive Test installation.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ ${1:-} == --consent-fixture-bw && ${2:-} =~ ^[a-zA-Z0-9][a-zA-Z0-9_.@-]*$ ]] || exit 2
host=$2
repo="$PWD/target/freefall-upstream"
[[ $(git -C "$repo" rev-parse HEAD) == 67d375713405aab12cea4bc5eadab121d822af71 ]]
git -C "$repo" diff --quiet HEAD -- src clients app/Resources/FixtureApp-Info.plist
exec 9>target/ff-drive-lab.lock
flock 9
root=$(mktemp -d "$PWD/target/mac-routines.XXXXXX")
echo "$root"
remote=$(ssh -oBatchMode=yes "$host" 'test -d "/Applications/Freefall Drive Test.app" && mktemp -d /tmp/ff-mac.XXXXXX')
[[ $remote =~ ^/tmp/ff-mac\.[a-zA-Z0-9]+$ ]]
echo "Mac log directory $remote"
scp -q tests/flows/{Fixture.swift,mac_routines.py} "$repo/app/Resources/FixtureApp-Info.plist" "$host:$remote/"
ssh -oBatchMode=yes "$host" "cd $remote && mkdir -p named/FixtureApp.app/Contents/MacOS && cp FixtureApp-Info.plist named/FixtureApp.app/Contents/Info.plist && swiftc Fixture.swift -o named/FixtureApp.app/Contents/MacOS/FixtureApp && codesign -fs - named/FixtureApp.app"
export PYTHONPATH="$repo/src" PYTHONDONTWRITEBYTECODE=1
source scripts/bw-tunnel.sh
trap 'kill "$tunnel" 2>/dev/null || true' EXIT
export FREEFALL_VLLM_BASE_URL=http://127.0.0.1:$port/v1 FREEFALL_REASONING_EFFORT=none
curl -q -fs --retry 5 --retry-connrefused --max-time 4 --noproxy '*' "$FREEFALL_VLLM_BASE_URL/models" |grep -q coder390
free_port() {
    python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'
}
trial() (
    kind=$1
    out=$root/$kind
    mkdir "$out"
    p=$(free_port)
    HOME="$out" FREEFALL_DRIVE_ALLOWED=true target/ff-env/bin/python -u -m freefall serve --host 127.0.0.1 --port "$p" --provider vllm:coder390 --decider local --runs-dir "$out/runs" >"$out/brain.log" 2>&1 &
    brain=$!
    adapter=
    trap 'kill "$brain" ${adapter:+"$adapter"} 2>/dev/null || true' EXIT
    sleep 2
    kill -0 "$brain"
    proxy=$(free_port)
    target/ff-env/bin/python tests/flows/routine_adapter.py "$proxy" "$p" "$out" "$kind" >"$out/adapter.log" 2>&1 &
    adapter=$!
    sleep 1
    kill -0 "$adapter"
    ssh -R "127.0.0.1:$p:127.0.0.1:$proxy" -oBatchMode=yes -oExitOnForwardFailure=yes "$host" "cd $remote && /usr/bin/python3 -u mac_routines.py $kind $p named/$kind" |tee "$out/log"
)
for kind in Pair Steps Form Single Wizard Triple; do trial "$kind"; done
python3 tests/flows/score_routines.py "$root"/{Single,Pair,Form,Steps,Wizard,Triple} >"$root/results.csv"
