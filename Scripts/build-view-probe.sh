#!/bin/bash
# Builds the view probe: the library Tether inserts into an app it launches on an iOS simulator to
# read the app's view hierarchy, with no SDK in the app (see Packages/TetherViewProbe/PROTOCOL.md).
#
#   Scripts/build-view-probe.sh            build when a source changed
#   Scripts/build-view-probe.sh --force    build anyway
#
# Produces (gitignored):
#   Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib   arm64 and x86_64, iOS Simulator
#
# The build is reproducible: the same sources and Xcode give the same bytes (no timestamps or
# paths are embedded, and the signature is ad hoc). Warnings are errors.
# Needs Xcode with the iOS Simulator SDK. Wrap it in Scripts/heavy.sh when you run it yourself.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROBE="$ROOT/Packages/TetherViewProbe/Probe"
OUTPUT_DIR="$PROBE/build"
OUTPUT="$OUTPUT_DIR/TetherViewProbe.dylib"
# The oldest simulator runtime the probe supports. It is the simulator's iOS version that
# counts, not the app's deployment target.
MINIMUM_IOS="17.0"

sources=("$PROBE"/Sources/*.m)
inputs=("${sources[@]}" "$PROBE"/Sources/*.h "$0")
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
echo "==> TetherViewProbe.dylib (iOS Simulator, arm64 and x86_64)"
# Compile from the source folder with relative paths and map it away, so no absolute path of
# this checkout ends up in the binary.
(
    cd "$PROBE/Sources"
    ZERO_AR_DATE=1 xcrun --sdk iphonesimulator clang \
        -dynamiclib -fobjc-arc -fmodules -O2 \
        -Wall -Wextra -Wno-unused-parameter -Werror \
        -ffile-prefix-map="$PROBE/Sources"=. \
        -arch arm64 -arch x86_64 \
        -mios-simulator-version-min="$MINIMUM_IOS" \
        -install_name "@rpath/TetherViewProbe.dylib" \
        -framework Foundation -framework UIKit -framework QuartzCore -framework ImageIO -framework WebKit \
        "${sources[@]##*/}" \
        -o "$OUTPUT.tmp"
)
# The simulator loads only signed code; an ad hoc signature is enough.
codesign --force --sign - "$OUTPUT.tmp" 2>/dev/null || { echo "error: could not sign $OUTPUT" >&2; exit 1; }
mv -f "$OUTPUT.tmp" "$OUTPUT"
