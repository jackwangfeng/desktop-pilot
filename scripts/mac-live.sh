#!/bin/bash
# Usage: scripts/mac-live.sh user@mac [--bw|--web|--native|--cli|--mcp]. For another window set PILOT_SOCKET explicitly.
set -euo pipefail
cd "$(dirname "$0")/.."
host=${1:?Supply SSH user@host}
shift
[[ $host != -* ]] || exit 2
remote=${PILOT_SOCKET:-}
if [[ -z $remote ]]; then
    remote=$(ssh -n -oBatchMode=yes "$host" 'for name in DesktopPilot-Rust DesktopPilot-Hybrid DesktopPilot; do f="$HOME/Library/Caches/$name-demo.socket"; if test -f "$f" && test -S "$(cat "$f")";then cat "$f"; exit 0;fi;done;exit 1')
fi
[[ $remote =~ ^/tmp/DesktopPilot-[0-9A-Fa-f-]{36}/live\.sock$ ]] || { echo "Invalid Mac socket path" >&2; exit 2; }
dir=$(mktemp -d /tmp/dp-client.XXXXXXXX)
cleanup(){
    if [[ -n ${tunnel:-} ]];then kill "$tunnel" 2>/dev/null || true;fi
    if [[ -n ${forward:-} ]];then kill "$forward" 2>/dev/null || true;wait "$forward" || true;fi
    unlink "$dir/live.sock" 2>/dev/null || true
    rmdir "$dir"
}
trap cleanup EXIT
ssh -n -N -S none -oBatchMode=yes -oExitOnForwardFailure=yes -L "$dir/live.sock:$remote" "$host" &
forward=$!
for i in {1..100};do
    if [[ -S $dir/live.sock ]];then break;fi
    sleep .1
done
test -S "$dir/live.sock"
case ${1:-} in
    --web) target/release/pilot-gateway "$dir/live.sock" viewer/build/web; exit ;;
    --native)
        case $(uname -s) in
            Linux) PILOT_SOCKET="$dir/live.sock" viewer/build/linux/*/release/bundle/pilot_viewer ;;
            Darwin) PILOT_SOCKET="$dir/live.sock" "viewer/build/macos/Build/Products/Release/DesktopPilot.app/Contents/MacOS/DesktopPilot" ;;
            *) echo 'Unsupported native platform' >&2; exit 2 ;;
        esac
        exit ;;
    --cli) shift; target/release/pilot-cli "$dir/live.sock" "$@"; exit ;;
    --mcp) target/release/pilot-mcp "$dir/live.sock"; exit ;;
esac
if [[ ${1:-} == --bw ]];then
    source scripts/bw-tunnel.sh
    shift
    set -- --port "$port" "$@"
fi
if [[ -z ${PILOT_SOCKET:-} ]];then
    set -- --goal "Fill Ticket number with the six-digit ticket shown above it and click Verify once. Return done if Verified is already shown." "$@"
fi
python=/usr/bin/python3
if [[ -x target/live-env/bin/python ]];then python=target/live-env/bin/python;fi
"$python" scripts/pilot_live.py "$dir/live.sock" "$@"
