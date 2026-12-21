#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
host=${1:?supply SSH host}
cargo build --release --locked --target x86_64-unknown-linux-musl
tmp=$(ssh "$host" mktemp -d)
[[ $tmp == /tmp/tmp.?????????? ]]
trap 'ssh "$host" "rm -rf -- $tmp"' EXIT
scp target/x86_64-unknown-linux-musl/release/desktop-pilot-relay desktop-pilot-relay.{service,conf} "$host:$tmp/"
ssh "$host" "cd $tmp && bash -se" <<'SETUP'
set -euo pipefail
name=desktop-pilot-relay
conf=/etc/nginx/conf.d/$name.conf
unit=/etc/systemd/system/$name.service
bin=/usr/local/lib/$name/$name
if [[ -e $conf || -e $unit || -e $bin ]];then
 echo 'Deployment already exists. Review before updating.' >&2; exit 1
fi
nginx -t
rollback(){
 rm -f "$conf"
 systemctl disable --now "$name" || true
 rm -f "$unit" "$bin"
 systemctl daemon-reload
}
trap rollback ERR
install -Dm755 "$name" "$bin"
install -m644 "$name.service" "$unit"
systemctl daemon-reload
systemctl enable --now "$name"
sleep 1
systemctl is-active --quiet "$name"
install -m644 "$name.conf" "$conf"
nginx -t
systemctl reload nginx
SETUP
