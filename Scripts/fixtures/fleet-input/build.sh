#!/bin/bash
# Temporary color target and host decoder, built inside the live test lock.
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
out="$2"
xcrun --sdk macosx clang -fobjc-arc -Werror -framework Foundation -framework ImageIO \
    -framework CoreGraphics "$src/color.m" -o "$out/color"
case "$1" in
ios)
    mkdir "$out/Pulse.app"
    cp "$src/Info.plist" "$out/Pulse.app/"
    xcrun --sdk iphonesimulator clang -target "$(uname -m)-apple-ios17.0-simulator" \
        -fobjc-arc -Werror -framework UIKit -framework Foundation -framework CoreGraphics \
        "$src/Pulse.m" -o "$out/Pulse.app/Pulse"
    codesign -s - "$out/Pulse.app"
    ;;
android)
    bash "$src/../android-session/build.sh" "$out/Pulse.apk" pulse
    ;;
*) exit 64 ;;
esac
