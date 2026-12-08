#!/bin/bash
# Builds the hinge angle watcher Tether runs inside an iPhone Duo simulator
# (see Packages/TetherSimulator/DuoAngleWatcher/README.md).
#
#   Scripts/build-duo-angle-watcher.sh           build when a source changed
#   Scripts/build-duo-angle-watcher.sh --force   build anyway
#
# Produces (gitignored):
#   Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher
# Needs Xcode with the iOS Simulator SDK. Wrap it in Scripts/heavy.sh when you run it yourself.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WATCHER="$ROOT/Packages/TetherSimulator/DuoAngleWatcher"
SOURCE="$WATCHER/TetherDuoAngleWatcher.m"
OUTPUT_DIR="$WATCHER/build"
OUTPUT="$OUTPUT_DIR/TetherDuoAngleWatcher"
MINIMUM_IOS="17.0"

if [[ "${1:-}" != "--force" && -f "$OUTPUT" && ! "$SOURCE" -nt "$OUTPUT" && ! "$0" -nt "$OUTPUT" ]]; then
    exit 0
fi

mkdir -p "$OUTPUT_DIR"
echo "==> TetherDuoAngleWatcher (iOS Simulator, arm64 and x86_64)"
xcrun --sdk iphonesimulator clang \
    -fobjc-arc -fmodules -O2 \
    -Wall -Wextra -Werror \
    -arch arm64 -arch x86_64 \
    -mios-simulator-version-min="$MINIMUM_IOS" \
    -framework Foundation \
    "$SOURCE" \
    -o "$OUTPUT.tmp"
# The simulator loads only signed code; an ad hoc signature is enough.
codesign --force --sign - "$OUTPUT.tmp" 2>/dev/null || { echo "error: could not sign $OUTPUT" >&2; exit 1; }
mv -f "$OUTPUT.tmp" "$OUTPUT"
