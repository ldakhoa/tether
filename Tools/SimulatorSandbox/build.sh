#!/bin/sh
# Builds SandboxProbe.app into the folder given as the only argument.
set -eu
out=${1:?usage: build.sh <output folder>}
here=$(cd "$(dirname "$0")" && pwd)
app="$out/SandboxProbe.app"
rm -rf "$app"
mkdir -p "$app"
cp "$here/Probe-Info.plist" "$app/Info.plist"
target=arm64-apple-ios17.0-simulator
xcrun --sdk iphonesimulator clang -Wall -Werror -fobjc-arc -Os -target "$target" -framework UIKit \
    "$here/Probe.m" -o "$app/SandboxProbe"
codesign --force --sign - "$app"
echo "$out"
