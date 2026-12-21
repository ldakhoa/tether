#!/bin/bash
# Build the Swift package resource in scratch space without modifying a checkout.
set -euo pipefail
bundle="$PWD/$1"
export PATH="$NODE_BIN:/usr/bin:/bin:/usr/sbin:/sbin"
scratch=$(mktemp -d "${TMPDIR:-/tmp}/tether-web.XXXXXX")
trap 'rm -rf "$scratch"' EXIT
export HOME="$scratch" npm_config_update_notifier=false npm_config_audit=false npm_config_fund=false
for dir in Packages/TetherRemote/Web Packages/TetherWebShared Fleet/Web; do
    mkdir -p "$scratch/$dir"
    cp -RL "$dir/." "$scratch/$dir/"
done
web="$scratch/Packages/TetherRemote/Web"
for wasm in "$2" "$3"; do
    "$BINDGEN" --target web --remove-name-section --remove-producers-section --out-dir "$web/src/pkg" "$wasm"
done
for dir in "$web" "$scratch/Fleet/Web"; do
    (cd "$dir" && npm ci --ignore-scripts)
done
(cd "$web" && npm run --silent build)
mkdir -p "$bundle"
cp -R "$scratch/Packages/TetherRemote/Sources/TetherRemoteHost/Web" "$bundle/"
test -s "$bundle/Web/index.html"
test -s "$bundle/Web/dashboard/ui.js"
