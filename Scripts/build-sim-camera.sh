#!/bin/bash
# Builds the camera library Tether injects into apps it launches on an iOS simulator with the
# camera on (see Packages/TetherSimulator/SimCamera/README.md).
#
#   Scripts/build-sim-camera.sh                 build when a source changed
#   Scripts/build-sim-camera.sh --force         build anyway
#
# Produces (gitignored):
#   Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib   arm64 and x86_64, iOS Simulator
#
# The Tether app's build runs this script and copies the library into Tether.app's Resources.
# Needs Xcode with the iOS Simulator SDK. Wrap it in Scripts/heavy.sh when you run it yourself.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SIMULATOR="$ROOT/Packages/TetherSimulator"
SOURCE="$SIMULATOR/SimCamera/TetherSimCamera.m"
FEED_DIR="$SIMULATOR/Sources/TetherCameraFeed"
OUTPUT_DIR="$SIMULATOR/SimCamera/build"
OUTPUT="$OUTPUT_DIR/TetherSimCamera.dylib"
# The oldest simulator runtime the library supports. Apps with an older deployment target still
# get it on a newer simulator; it is the simulator's iOS version that counts.
MINIMUM_IOS="17.0"

inputs=("$SOURCE" "$FEED_DIR/TetherCameraFeed.c" "$FEED_DIR/include/TetherCameraFeed.h" "$0")
if [[ "${1:-}" != "--force" && -f "$OUTPUT" ]]; then
    stale=0
    for input in "${inputs[@]}"; do
        if [[ "$input" -nt "$OUTPUT" ]]; then stale=1; fi
    done
    if [[ "$stale" == 0 ]]; then
        exit 0
    fi
fi

mkdir -p "$OUTPUT_DIR"
echo "==> TetherSimCamera.dylib (iOS Simulator, arm64 and x86_64)"
# Leave room for Homebrew to relocate the install name into its prefix.
xcrun --sdk iphonesimulator clang \
    -dynamiclib -fobjc-arc -fmodules -O2 \
    -Wall -Wextra -Wno-unused-parameter -Werror \
    -arch arm64 -arch x86_64 \
    -mios-simulator-version-min="$MINIMUM_IOS" \
    -install_name "@rpath/TetherSimCamera.dylib" \
    -Wl,-headerpad_max_install_names \
    -I "$FEED_DIR/include" \
    -framework Foundation -framework AVFoundation -framework CoreMedia -framework CoreVideo \
    -framework Accelerate -framework ImageIO -framework QuartzCore -framework UIKit \
    -framework UniformTypeIdentifiers \
    "$SOURCE" "$FEED_DIR/TetherCameraFeed.c" \
    -o "$OUTPUT.tmp"
# The simulator loads only signed code; an ad hoc signature is enough.
codesign --force --sign - "$OUTPUT.tmp" 2>/dev/null || { echo "error: could not sign $OUTPUT" >&2; exit 1; }
mv -f "$OUTPUT.tmp" "$OUTPUT"
