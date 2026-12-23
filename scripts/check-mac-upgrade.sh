#!/bin/bash
# Check a candidate without launching it or changing any privacy grants.
set -euo pipefail
old=${1:?installed app required}
new=${2:?candidate app required}
for app in "$old" "$new"; do
    codesign --verify --deep --strict "$app"
done
requirement=$(codesign -d -r- "$old" 2>&1 | sed -En 's/^(# )?designated => //p')
if [[ -z "$requirement" ]]; then
    echo 'Installed app has no readable designated requirement.' >&2
    exit 1
fi
if ! codesign --verify --strict -R="$requirement" "$new"; then
    echo 'Signing identity changed. Do not automatically replace the installed app.' >&2
    exit 1
fi
echo 'Candidate satisfies the installed app signing requirement.'
