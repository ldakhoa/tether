#!/bin/bash
# Builds the library Tether loads into a simulator that a Fleet worker keeps in a sandbox (see
# Packages/TetherSimulator/SimSandbox/README.md).
#
#   Scripts/build-sim-sandbox.sh                 build when a source changed
#   Scripts/build-sim-sandbox.sh --force         build anyway
#
# Produces (gitignored):
#   Packages/TetherSimulator/SimSandbox/build/TetherSimSandbox.dylib   arm64 and x86_64, iOS Simulator
#
# The Tether app's build runs this script and copies the library into Tether.app's Resources.
# Needs Xcode with the iOS Simulator SDK. Wrap it in Scripts/heavy.sh when you run it yourself.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SOURCE="$ROOT/Packages/TetherSimulator/SimSandbox/TetherSimSandbox.c"
OUTPUT_DIR="$ROOT/Packages/TetherSimulator/SimSandbox/build"
OUTPUT="$OUTPUT_DIR/TetherSimSandbox.dylib"
MINIMUM_IOS="17.0"

if [[ "${1:-}" != "--force" && -f "$OUTPUT" && ! "$SOURCE" -nt "$OUTPUT" && ! "$0" -nt "$OUTPUT" ]]; then
    exit 0
fi

mkdir -p "$OUTPUT_DIR"
echo "==> TetherSimSandbox.dylib (iOS Simulator, arm64 and x86_64)"
# Leave room for Homebrew to relocate the install name into its prefix. The simulator SDK does not
# list sandbox_check, which every runtime has, so it is looked up when the library loads.
xcrun --sdk iphonesimulator clang \
    -dynamiclib -O2 \
    -Wall -Wextra -Werror \
    -arch arm64 -arch x86_64 \
    -mios-simulator-version-min="$MINIMUM_IOS" \
    -install_name "@rpath/TetherSimSandbox.dylib" \
    -Wl,-headerpad_max_install_names -Wl,-U,_sandbox_check \
    "$SOURCE" -o "$OUTPUT.tmp"
# The simulator loads only signed code; an ad hoc signature is enough.
codesign --force --sign - "$OUTPUT.tmp" 2>/dev/null || { echo "error: could not sign $OUTPUT" >&2; exit 1; }
mv -f "$OUTPUT.tmp" "$OUTPUT"
