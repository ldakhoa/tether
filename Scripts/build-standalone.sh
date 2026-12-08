#!/bin/bash
# Build the command-line tools and daemon into build/standalone.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
configuration=release
binding_flags=()
case "${1:-}" in
    --debug) configuration=debug; binding_flags=(--debug); shift ;;
esac
if (( $# )); then
    echo 'usage: Scripts/build-standalone.sh [--debug]' >&2
    exit 64
fi

Scripts/build-core.sh "${binding_flags[@]+${binding_flags[@]}}"
Scripts/build-sim-camera.sh
Scripts/build-duo-angle-watcher.sh

jobs="${JOBS:-8}"
daemon=(swift build --package-path Packages/TetherDaemon -c "$configuration" -j "$jobs" -Xswiftc -warnings-as-errors)
recording=(swift build --package-path Packages/TetherRecording -c "$configuration" -j "$jobs")
"${recording[@]}" --product tether-recording-inspect
"${daemon[@]}" --product tether-daemon
daemon_bin="$("${daemon[@]}" --show-bin-path)"
recording_bin="$("${recording[@]}" --show-bin-path)"

mkdir -p build
staging="$(mktemp -d "$PWD/build/.standalone.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
mkdir "$staging/bin"
cp Core/build/{tether,tether-mcp} "$daemon_bin/tether-daemon" "$recording_bin/tether-recording-inspect" "$staging/bin/"
cp Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib \
   Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher "$staging/bin/"
for bundle in "$daemon_bin/"*.bundle; do
    if [[ -d "$bundle" ]]; then ditto "$bundle" "$staging/bin/$(basename "$bundle")"; fi
done
rm -rf build/standalone
mv "$staging" build/standalone

cat <<'USAGE'
Standalone tools are in build/standalone/bin.
  export PATH="$PWD/build/standalone/bin:$PATH"
  export TETHER_MCP_SOCKET=/tmp/tether-standalone/mcp.sock
  export TETHER_MCP_NO_LAUNCH=1
  tether-daemon --demo --detached
  # In another terminal with the same exports:
  tether devices
  # Configure an MCP client to run tether-mcp with the same environment.
USAGE
