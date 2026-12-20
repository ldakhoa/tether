#!/bin/bash
set -euo pipefail
src="$(cd "$(dirname "$0")" && pwd)"
app="$1/SessionProbe.app"
mkdir "$app"
cp "$src/Info.plist" "$app/"
# Simulator targets carry app entitlements in the executable's
# __TEXT section, separate from the ad hoc macOS signature.
xcrun --sdk iphonesimulator clang -target "$(uname -m)-apple-ios17.0-simulator" \
    -fobjc-arc -Werror -framework UIKit -framework Foundation -framework Security \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __entitlements -Xlinker "$src/SessionProbe.entitlements" \
    -framework AVFoundation -framework CoreLocation -framework CFNetwork \
    "$src/SessionProbe.m" "$src/PrivateNetworkProbe.m" -o "$app/SessionProbe"
codesign -s - "$app"
