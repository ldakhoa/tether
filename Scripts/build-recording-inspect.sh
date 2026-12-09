#!/bin/bash
# Builds the offline recording inspector for the Mac app's Helpers folder.
# Run with --force to rebuild even when the inputs match the stamp.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PACKAGE="$ROOT/Packages/TetherRecording"
CORE="$ROOT/Packages/TetherCore"
BIN="$PACKAGE/.build/release/tether-recording-inspect"
STAMP="$PACKAGE/.build/recording-inspect.stamp"

fingerprint="$(
    find "$PACKAGE/Sources" "$CORE/Sources/TetherCore" -type f -print0 |
        xargs -0 shasum -a 256 | LC_ALL=C sort
    shasum -a 256 "$PACKAGE/Package.swift" "$CORE/Package.swift" "$0"
    xcrun swift --version 2>&1
)"
if [[ "${1:-}" != "--force" && -x "$BIN" && -f "$STAMP" && "$(cat "$STAMP")" == "$fingerprint" ]]; then
    exit 0
fi

echo "==> tether-recording-inspect (macOS)"
env -u SDKROOT xcrun swift build --package-path "$PACKAGE" --configuration release --product tether-recording-inspect -j 8
stamp_tmp="$(mktemp "$STAMP.XXXXXX")"
trap 'rm -f "$stamp_tmp"' EXIT
printf '%s\n' "$fingerprint" > "$stamp_tmp"
mv -f "$stamp_tmp" "$STAMP"
